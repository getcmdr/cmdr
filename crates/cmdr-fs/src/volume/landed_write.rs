//! What [`Volume::write_and_land`](super::Volume::write_and_land) did: a small
//! file's bytes on a temp, and maybe the rename to its final name with them.

use super::{StreamWritten, VolumeError};

/// How far a write that also gives the file its final name got. Every answer is
/// about a file whose bytes were all taken, but for [`Self::Unstaged`]'s
/// unanswered one. A write that failed before that is the call's own `Err`, and
/// left nothing at the final name.
#[derive(Debug)]
pub enum LandedWrite {
    /// The file is whole at its final name with its metadata on, and its temp is
    /// gone.
    Landed(StreamWritten),
    /// The file is whole on the temp with its metadata on, and nobody asked for
    /// the rename. The caller lands it.
    OnTemp(StreamWritten),
    /// The file is whole on the temp, and the server refused to rename it
    /// ([`VolumeError::AlreadyExists`]: something has the name). Its metadata
    /// isn't on.
    RenameRefused(VolumeError),
    /// The file is whole under ONE of the two names, and the connection was lost
    /// before anyone could say which, or before the metadata was all on.
    CutOff(VolumeError),
    /// This server won't have the file staged (it may add files, not rename or
    /// delete them), so it was written straight at its final name, which had to
    /// be free.
    Unstaged(UnstagedWrite),
}

/// A small file written straight at its final name
/// ([`LandedWrite::Unstaged`]).
#[derive(Debug)]
pub enum UnstagedWrite {
    /// The file is whole at its final name with its metadata on. `temp_left` when
    /// the temp was made before the server refused to rename it, so it may still
    /// be there.
    Landed {
        /// What was written.
        written: StreamWritten,
        /// Whether a temp may be left to delete.
        temp_left: bool,
    },
    /// The connection was lost under the create, or before the metadata was on:
    /// the file at the final name may be this one, whole or not, or not be there.
    Unanswered(VolumeError),
}
