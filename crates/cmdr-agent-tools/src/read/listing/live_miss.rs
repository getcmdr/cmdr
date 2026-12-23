//! A live read's budget and the misses it answers instead of rows: shared by
//! the privacy gate (`gate.rs`) and the read itself (`live.rs`), so neither
//! depends on the other for its vocabulary.

use std::time::Duration;

use crate::place::{Location, LocationMissResult, MissToken};

/// The timeout policy, as values so the tests can shrink them. The shape of
/// `inspect_file`'s `RunnerConfig`, for one read instead of many.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LiveReadConfig {
    /// The read's whole budget, cooperative window plus grace.
    pub timeout: Duration,
    /// How long after the read is asked to stop it may still answer before it's
    /// abandoned. Shorter than `timeout`.
    pub cancel_grace: Duration,
}

/// Production budgets: a folder of 10,000 entries over a slow share lists well
/// inside this, and a wedged mount stops costing the turn after it.
pub(crate) const LIVE_READ: LiveReadConfig = LiveReadConfig {
    timeout: Duration::from_secs(10),
    cancel_grace: Duration::from_secs(1),
};

/// Why the privacy gate refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrivacyGate {
    /// The Full Disk Access question is still open, so touching a guarded place
    /// would stack a macOS prompt on top of it. Nothing was read.
    Pending,
    /// macOS privacy refused a read Cmdr attempted.
    Refused,
}

/// Why a live read didn't answer in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stall {
    /// The read ran out its budget and was abandoned.
    Deadline,
    /// An earlier live read on this volume is still waiting for it, so this one
    /// didn't start.
    Busy,
    /// The volume dropped out from under the read (disconnected, timed out).
    Failed,
}

/// Another live volume, for telling a link that leaves this one where it lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OtherVolume {
    pub volume_id: String,
    pub name: String,
    pub root: String,
}

/// What a live read answers instead of rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LiveMiss {
    NeedsDiskAccess(PrivacyGate),
    Unreachable(Stall),
    NotFound,
    /// The target is there but holds no folder to list: a file.
    NotAFolder,
    /// The target is, or goes through, an archive nested deeper than Cmdr browses
    /// (`VolumeError::NestedArchive`, past `MAX_ARCHIVE_NESTING`).
    NestedArchive,
    /// The target is an archive inside an archive too large to unpack for
    /// browsing (`VolumeError::NestedArchiveTooLarge`).
    NestedArchiveTooLarge,
    /// The target is a file named like an archive that Cmdr can't open: damaged
    /// (`VolumeError::ArchiveDamaged`), or not an archive or one it doesn't read
    /// (an archive route's `VolumeError::NotSupported`). Reading again reads the
    /// same bytes.
    ArchiveUnreadable,
    /// The target is an archive past what Cmdr spends on reading one
    /// (`VolumeError::ArchiveTooLarge`): it may be fine, and another app may open it.
    ArchiveTooLarge,
    /// The target is a multi-part archive (a RAR set) whose later part `part`
    /// isn't beside it (`VolumeError::MissingArchivePart`): the volume answers
    /// fine, the set is incomplete.
    MissingArchivePart {
        part: String,
    },
    /// The target is a link that leads off this volume: refused, never followed.
    LeadsOffVolume {
        to: Option<OtherVolume>,
        path: String,
    },
    /// The index's scanner skips a folder on the way to the target on purpose.
    Excluded {
        name: String,
    },
    PermissionDenied,
    Cancelled,
}

impl LiveMiss {
    /// This miss as the location contract's one wire shape. `reconnects`: the volume is a
    /// session Cmdr owns (`live.rs::reconnects`), so a dropped read is worth waiting out.
    pub(crate) fn into_result(self, location: &Location, volume_name: &str, reconnects: bool) -> LocationMissResult {
        let (token, detail) = match self {
            LiveMiss::NeedsDiskAccess(PrivacyGate::Pending) => (
                MissToken::NeedsDiskAccess,
                "Reading this folder would make macOS ask for permission while Cmdr's Full Disk Access question is still open, so Cmdr didn't read it. Tell the user to answer that question in Cmdr first.".to_string(),
            ),
            LiveMiss::NeedsDiskAccess(PrivacyGate::Refused) => (
                MissToken::NeedsDiskAccess,
                "macOS privacy settings refused Cmdr this folder. Tell the user they can grant Full Disk Access in System Settings › Privacy & Security.".to_string(),
            ),
            LiveMiss::Unreachable(Stall::Deadline) => (
                MissToken::Unreachable,
                format!(
                    "{volume_name} didn't answer within {} seconds, so Cmdr stopped waiting. Tell the user it seems unresponsive; retrying right away won't help.",
                    LIVE_READ.timeout.as_secs()
                ),
            ),
            LiveMiss::Unreachable(Stall::Busy) => (
                MissToken::Unreachable,
                format!(
                    "An earlier read on {volume_name} is still waiting for it to answer, so this one didn't start. Tell the user it seems unresponsive; retrying right away won't help."
                ),
            ),
            // A session Cmdr owns that drops mid-read comes back on its own (the frontend's
            // backoff loop), so the miss points at the way to wait for it rather than at the
            // user. Telling the model to "tell the user" here is how a NAS that reconnected
            // nine seconds later was written off for the whole answer.
            LiveMiss::Unreachable(Stall::Failed) if reconnects => (
                MissToken::Unreachable,
                format!(
                    "{volume_name} stopped answering while Cmdr read it, so its connection probably dropped, and Cmdr is reconnecting it. Call `connect_volume` with volumeId `{}` if you have it, which waits for the reconnect; otherwise wait a few seconds. Then read this again. If it doesn't come back, tell the user it seems disconnected.",
                    location.volume_id
                ),
            ),
            LiveMiss::Unreachable(Stall::Failed) => (
                MissToken::Unreachable,
                format!("{volume_name} stopped answering while Cmdr read it. Tell the user it may have disconnected."),
            ),
            LiveMiss::NotFound => (
                MissToken::NotFound,
                format!("Nothing is at this path on {volume_name}. List its parent folder to check the spelling."),
            ),
            // A file read as a dropped volume sent the model off to tell the user their
            // boot disk had disconnected.
            LiveMiss::NotAFolder => (
                MissToken::NotAFolder,
                "This path is a file, so there's no folder to list. Call `inspect_file` to read about it, or list its parent folder.".to_string(),
            ),
            LiveMiss::NestedArchive => (
                MissToken::NotAFolder,
                "This path is an archive nested deeper inside other archives than Cmdr opens, so there's no folder to list. Call `inspect_file` to read about it, or list the folder holding it.".to_string(),
            ),
            LiveMiss::NestedArchiveTooLarge => (
                MissToken::NotAFolder,
                "This path is an archive inside another archive, too large for Cmdr to unpack for browsing, so there's no folder to list. Tell the user they can copy it out of the archive and open the copy.".to_string(),
            ),
            LiveMiss::ArchiveUnreadable => (
                MissToken::NotAFolder,
                "This path is a file named like an archive, but Cmdr can't open it: it's damaged, or not an archive Cmdr reads, so there's no folder to list. Call `inspect_file` to read about it, or list the folder holding it.".to_string(),
            ),
            LiveMiss::ArchiveTooLarge => (
                MissToken::NotAFolder,
                "This path is an archive too large for Cmdr to browse: it holds too many items, or reading it takes too much memory. It isn't known to be damaged. Tell the user another app may open it, or that they can unpack it to a folder and work there.".to_string(),
            ),
            // Read as a dropped volume, it would send the model off to report a
            // disconnect; the fix is the user's: bring the part back.
            LiveMiss::MissingArchivePart { part } => (
                MissToken::NotFound,
                format!(
                    "This archive is one part of a multi-part set, and its part `{part}` isn't in the same folder, so Cmdr can't list it. Tell the user to put that part back beside it."
                ),
            ),
            LiveMiss::LeadsOffVolume { to: Some(to), path } => (
                MissToken::NotFound,
                format!(
                    "This path is a link to `{path}` on {}, so it isn't read here. List that path with volumeId `{}` instead.",
                    to.name, to.volume_id
                ),
            ),
            LiveMiss::LeadsOffVolume { to: None, path } => (
                MissToken::NotFound,
                format!("This path is a link to `{path}`, outside {volume_name}, so Cmdr doesn't follow it."),
            ),
            LiveMiss::Excluded { name } => (
                MissToken::Excluded,
                format!(
                    "`{name}` is system data the drive index leaves out on purpose, so Cmdr doesn't list it either."
                ),
            ),
            LiveMiss::PermissionDenied => (
                MissToken::PermissionDenied,
                "The folder's own permissions don't let Cmdr read it. Full Disk Access won't change that; whoever owns the folder can.".to_string(),
            ),
            LiveMiss::Cancelled => (
                MissToken::Cancelled,
                "The user stopped this turn while the folder was being read.".to_string(),
            ),
        };
        LocationMissResult::on(location, token, detail)
    }
}
