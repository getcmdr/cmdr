//! What the Change attributes dialog confirms, as it crosses IPC: only the touched bits, by
//! name, plus smart execute and "Also change what's inside". Becomes the engine's
//! `AttributeChange` and `AttributesInside` here, so the frontend never computes a result.

use crate::attributes::AttributesInside;
use cmdr_fs::metadata::{AttributeChange, BitChange, DosAttributes, UserFlags};
use serde::{Deserialize, Serialize};

/// A macOS flag the dialog offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AttributeFlag {
    /// Locked (`uchg`).
    Locked,
    /// Hidden (`UF_HIDDEN`).
    Hidden,
}

impl AttributeFlag {
    fn flags(self) -> UserFlags {
        match self {
            Self::Locked => UserFlags::LOCKED,
            Self::Hidden => UserFlags::HIDDEN,
        }
    }
}

/// A DOS attribute the dialog offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AttributeDos {
    /// Read-only (files only: the engine never writes it on a folder).
    ReadOnly,
    /// Hidden.
    Hidden,
    /// System.
    System,
    /// Archive.
    Archive,
}

impl AttributeDos {
    fn dos(self) -> DosAttributes {
        match self {
            Self::ReadOnly => DosAttributes::READ_ONLY,
            Self::Hidden => DosAttributes::HIDDEN,
            Self::System => DosAttributes::SYSTEM,
            Self::Archive => DosAttributes::ARCHIVE,
        }
    }
}

/// "Also change what's inside": which items inside the selected folders take the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AttributesInsideChoice {
    /// The files inside.
    Files,
    /// The folders inside.
    Folders,
    /// Both.
    Both,
}

/// The confirmed change. A bit both on and off can't reach the engine: the later `off`
/// wins, as `AttributeChange`'s builders keep the halves apart (the dialog never sends one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttributeChangeRequest {
    /// Mode bits (`0o7777`) to turn on.
    pub mode_on: u32,
    /// Mode bits to turn off.
    pub mode_off: u32,
    /// macOS flags to turn on.
    pub flags_on: Vec<AttributeFlag>,
    /// macOS flags to turn off.
    pub flags_off: Vec<AttributeFlag>,
    /// DOS attributes to turn on.
    pub dos_on: Vec<AttributeDos>,
    /// DOS attributes to turn off.
    pub dos_off: Vec<AttributeDos>,
    /// `chmod X`: an execute bit turned on lands on folders, and on files that already have one.
    pub smart_execute: bool,
    /// Also change what's inside the selected folders; `None` changes the selected items alone.
    pub inside: Option<AttributesInsideChoice>,
}

impl AttributeChangeRequest {
    /// The engine's per-bit change.
    pub fn change(&self) -> AttributeChange {
        let flags = |names: &[AttributeFlag]| names.iter().fold(UserFlags::NONE, |all, f| all.union(f.flags()));
        let dos = |names: &[AttributeDos]| names.iter().fold(DosAttributes::NONE, |all, d| all.union(d.dos()));
        AttributeChange::NONE
            .with_mode(self.mode_on, BitChange::On)
            .with_mode(self.mode_off, BitChange::Off)
            .with_flags(flags(&self.flags_on), BitChange::On)
            .with_flags(flags(&self.flags_off), BitChange::Off)
            .with_dos(dos(&self.dos_on), BitChange::On)
            .with_dos(dos(&self.dos_off), BitChange::Off)
            .with_smart_execute(self.smart_execute)
    }

    /// Which items inside the selected folders take it.
    pub fn inside(&self) -> Option<AttributesInside> {
        self.inside.map(|choice| match choice {
            AttributesInsideChoice::Files => AttributesInside::Files,
            AttributesInsideChoice::Folders => AttributesInside::Folders,
            AttributesInsideChoice::Both => AttributesInside::Both,
        })
    }
}

#[cfg(test)]
#[path = "attributes_request_test.rs"]
mod tests;
