//! App-path TEXT: the spelling a path is stored and sent as, and the one door that reads it
//! back. A pair, so a value written out and read in is the value it was, for any name.
//!
//! With escapes live ([`super::ESCAPES_LIVE`], one-way since 10f) both sides are the value's
//! own spelling, so every name round-trips, one that isn't Unicode text included. The pair
//! stays the named way text leaves and comes back (`as_str` / `into_string` are banned exits).
//! The operation log still reads the rows it wrote before the flip as literal text
//! ([`AppPathBuf::from_literal_store`], its escape mark): there an escape-range code point was
//! a name's own text, and its typed spelling escapes it.

use std::borrow::Cow;

use super::{AppPath, AppPathBuf, NotAnAppPath};

impl AppPath {
    /// The text this path is stored and sent as, for [`AppPathBuf::from_text`] to read back:
    /// the value's own spelling, escapes and all. Borrowed.
    ///
    /// # Errors
    ///
    /// Never: every app path has text since escapes went live. The `Result` stays until its
    /// callers drop their handling of the off state (`docs/specs/app-path-plan.md`, milestone 11).
    pub fn to_text(&self) -> Result<Cow<'_, str>, NotAnAppPath> {
        Ok(Cow::Borrowed(self.spelling()))
    }
}

impl AppPathBuf {
    /// Stored or wire `text` ([`AppPath::to_text`]'s) as the app path it spells, with this
    /// host's flavor: [`Self::from_wire`].
    ///
    /// # Errors
    ///
    /// As [`Self::from_wire`].
    pub fn from_text(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
        AppPathBuf::from_wire(text)
    }
}

#[cfg(test)]
#[path = "text_test.rs"]
mod tests;
