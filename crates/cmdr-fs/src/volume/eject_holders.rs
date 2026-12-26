//! Who holds a drive that wouldn't unmount, as the refusal names them. The scan that finds them is the
//! app's (`volume_lifecycle/eject/holders/`).

use serde::{Deserialize, Serialize};

/// One process that held the drive when the unmount was refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VolumeHolder {
    /// The process id, as the scan saw it.
    pub pid: u32,
    /// What to call it: an app's display name, a disk image's volume name, or the
    /// executable's own name (the last only for the log and MCP).
    pub name: String,
    /// The bundle id, when an app names this holder.
    pub bundle_id: Option<String>,
    /// What kind of holder it is, which is what picks the words.
    pub kind: HolderKind,
}

/// What kind of thing is holding the drive. It picks which sentence the refusal says,
/// so each variant is a decision, ❌ never a guess from a name or a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HolderKind {
    /// An app the person can switch to and close.
    App,
    /// A command-line tool or a helper with no app behind it.
    Tool,
    /// A disk image stored on this drive, which has to be ejected first.
    DiskImage,
    /// macOS itself (Spotlight, LaunchServices, Time Machine).
    System,
    /// Cmdr, which is a bug worth reporting.
    Cmdr,
    /// Named, but nothing said what kind it is.
    Unclassified,
}

/// Who held the drive when the last attempt was refused.
///
/// ❗ TWO answers, ❌ never one list. A scan that couldn't run, ran out of its budget,
/// or found the mount replaced under it names nobody, and reading that as "nobody is
/// holding it" would word a plainly-held drive as free. Only [`Self::Complete`] with an
/// empty list means the scan really found nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HolderScan {
    /// Every still-listed mount of the teardown was scanned, so `named` is the whole
    /// story. Empty means no same-uid process held the drive and no disk image is stored
    /// on it (any other holder under another uid is invisible to this scan).
    Complete {
        /// The holders, deduped by pid.
        named: Vec<VolumeHolder>,
    },
    /// The scan didn't cover every mount: it had nothing to scan, ran past its budget,
    /// or a mount's device changed under it. `named` is what it did see, ❌ never the
    /// whole story, and an empty one is ❌ never "nobody is holding it".
    Incomplete {
        /// The holders it managed to see, deduped by pid.
        named: Vec<VolumeHolder>,
    },
}

impl HolderScan {
    /// The answer before anything has scanned: nobody named, and ❌ not "nobody is
    /// holding it". What `unmount_tool::settle` builds a refusal with, until
    /// `run_teardown` runs the one scan.
    pub fn not_scanned() -> Self {
        Self::Incomplete { named: Vec::new() }
    }

    /// Everyone the scan could name, however far it got.
    pub fn named(&self) -> &[VolumeHolder] {
        match self {
            Self::Complete { named } | Self::Incomplete { named } => named,
        }
    }
}

impl std::fmt::Display for HolderScan {
    /// ❗ For logs and MCP replies only; the toast's words come from the typed value.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.named().is_empty() {
            return f.write_str(match self {
                Self::Complete { .. } => "held by nobody a same-uid scan can see",
                Self::Incomplete { .. } => "held by nobody anything could name",
            });
        }
        f.write_str("held by ")?;
        for (index, holder) in self.named().iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{} [{}, pid {}]", holder.name, holder.kind, holder.pid)?;
        }
        match self {
            Self::Complete { .. } => Ok(()),
            Self::Incomplete { .. } => f.write_str(", and maybe more the scan couldn't cover"),
        }
    }
}

impl std::fmt::Display for HolderKind {
    /// ❗ For logs and MCP replies only.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::App => "app",
            Self::Tool => "tool",
            Self::DiskImage => "disk image",
            Self::System => "system",
            Self::Cmdr => "Cmdr",
            Self::Unclassified => "unclassified",
        })
    }
}
