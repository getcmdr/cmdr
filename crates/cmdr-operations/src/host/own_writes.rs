//! "Cmdr is about to write here": every path the engine creates, replaces,
//! renames, or removes is announced first, so the host can tell the engine's own
//! writes from somebody else's. Cmdr's answer feeds the downloads watcher's
//! ignore set, through `host_wiring::operations::own_writes`, so a copy into
//! `~/Downloads` never pops a "new download" toast.

use cmdr_fs::app_path::AppPath;
use std::path::Path;

/// Where the engine announces its own writes.
///
/// ❗ **Announce BEFORE the syscall** (a rename: both ends), once per path per
/// file landing, ❌ never per chunk: the watcher's event can arrive before the
/// syscall returns, and an announce after it loses that race.
pub trait OwnWrites: Send + Sync {
    /// Cmdr is about to create, replace, rename, or remove `path`. Returns at
    /// once: it sits beside a syscall on every file landing.
    fn announce(&self, path: &Path);

    /// Test seam: whether the disk refuses the write to `path` that was announced, asked once as the
    /// write is about to happen ([`Announced::refusal`]).
    #[cfg(test)]
    fn refuses(&self, _path: &Path) -> bool {
        false
    }

    /// Test seam: the byte of the file at `source` that its drive can't read, and what the OS answers a
    /// read of it. Asked before each read of a source on the local disk
    /// ([`EngineHost::misread`](super::EngineHost::misread)).
    #[cfg(test)]
    fn bad_spot(&self, _source: &Path) -> Option<(u64, i32)> {
        None
    }

    /// Test seam: whether a rename onto `to`, right after this, gets no answer from the share it's on, and
    /// then whether the share did it ([`Announced::renamed_unanswered`]).
    #[cfg(test)]
    fn loses_the_answer(&self, _to: &Path) -> Option<bool> {
        None
    }
}

/// What a drive that can't read a spot of a file answers here: `EIO`, or Windows' `ERROR_CRC`.
#[cfg(test)]
pub(crate) const BAD_SPOT: i32 = if cfg!(windows) { 23 } else { 5 };

/// The answer for a host with nobody listening: a bench, a tool, an engine
/// before the app wired its own.
pub(super) struct NoOwnWrites;

impl OwnWrites for NoOwnWrites {
    fn announce(&self, _path: &Path) {}
}

/// A path the host heard about before the engine writes there.
///
/// Only [`EngineHost::announce`](super::EngineHost::announce) and
/// [`EngineHost::announce_app_on`](super::EngineHost::announce_app_on) make one, and the
/// writers that create or rename onto a path take that destination as an
/// `Announced`: `overwrite::stage_and_land_file` (and the copy strategies above
/// it), the local move's `rename_onto_free_name` and `move_resolved_into_place`,
/// and the volume engine's `StagedWrite::begin` (and fresh compress's
/// `begin_generated`). Calling one without announcing
/// first doesn't compile.
#[derive(Debug, Clone, Copy)]
pub struct Announced<'a>(&'a Path, #[cfg(test)] Refuser<'a>);

/// Who answers [`Announced::refusal`].
#[cfg(test)]
#[derive(Clone, Copy)]
struct Refuser<'a>(Option<&'a dyn OwnWrites>);

#[cfg(test)]
impl std::fmt::Debug for Refuser<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Refuser")
    }
}

impl<'a> Announced<'a> {
    #[cfg(not(test))]
    pub(super) fn new(path: &'a Path) -> Self {
        Self(path)
    }

    #[cfg(test)]
    pub(super) fn heard_by(path: &'a Path, host: &'a dyn OwnWrites) -> Self {
        Self(path, Refuser(Some(host)))
    }

    /// Test seam: `Err` when the test has the disk refuse this write, as a folder without the rights does.
    /// Each writer asks right where its own syscall would answer.
    #[cfg(test)]
    pub(crate) fn refusal(self) -> std::io::Result<()> {
        const NO_RIGHTS: i32 = if cfg!(windows) { 5 } else { 13 }; // ERROR_ACCESS_DENIED, EACCES
        match self.1.0.is_some_and(|host| host.refuses(self.0)) {
            true => Err(std::io::Error::from_raw_os_error(NO_RIGHTS)),
            false => Ok(()),
        }
    }

    /// Test seam: the rename of `from` onto this path, where the test has its answer lost.
    /// Each writer asks right before its own rename.
    #[cfg(test)]
    pub(crate) fn renamed_unanswered(self, from: &Path) -> std::io::Result<()> {
        let Some(did_it) = self.1.0.and_then(|host| host.loses_the_answer(self.0)) else {
            return Ok(());
        };
        if did_it {
            // ❗ Never over somebody's file: a server refuses that, and a refusal is an answer.
            crate::local_disk::rename_exclusive(from, self.0)?;
        }
        let timed_out = cmdr_fs::os_error::OsErrorClass::TimedOut.host_code();
        Err(std::io::Error::from_raw_os_error(
            timed_out.expect("every OS has a code for it"),
        ))
    }

    /// `path`, for a test that drives a writer directly and so stands in for
    /// the caller that would have announced it.
    #[cfg(test)]
    pub(crate) fn assumed(path: &'a Path) -> Self {
        Self(path, Refuser(None))
    }

    /// The announced path.
    pub(crate) fn path(self) -> &'a Path {
        self.0
    }
}

/// [`Announced`] for a path a volume addresses, held as the app path the volume
/// engine's writers take (`StagedWrite::begin`). Only
/// [`EngineHost::announce_app_on`](super::EngineHost::announce_app_on)
/// makes one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AnnouncedOnVolume<'a>(&'a AppPath);

impl<'a> AnnouncedOnVolume<'a> {
    pub(super) fn new(path: &'a AppPath) -> Self {
        Self(path)
    }

    /// `path`, for a test that drives a writer directly and so stands in for
    /// the caller that would have announced it.
    #[cfg(test)]
    pub(crate) fn assumed(path: &'a AppPath) -> Self {
        Self(path)
    }

    /// The announced path.
    pub(crate) fn path(self) -> &'a AppPath {
        self.0
    }
}
