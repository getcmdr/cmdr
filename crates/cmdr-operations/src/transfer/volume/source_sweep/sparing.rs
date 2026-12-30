//! What keeps an original in its place though its copy landed: something it wears that the copy lacks.
//! A move into a zip asks what the zip holds (`held_by_archive.rs`), and a move nobody was warned about
//! asks for streams that don't go along (`stream_losses.rs`). A folder counts for its own only when
//! nothing in it stays anyway.

use std::borrow::Cow;
use std::collections::HashSet;

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use super::super::super::super::held_by_archive::HeldByArchive;
use super::super::super::super::locked_sources::LockedPlan;
use super::super::super::super::volume_streams::would_lose_on_volume;
use super::super::transfer_error::{AtPath, PathedVolumeError};
use super::super::undated_originals::UndatedCheck;
use super::{Cut, FolderLeftovers, Sweep};

/// What one move's sweeps ask about an original before it goes.
#[derive(Clone, Copy)]
pub(crate) struct Sparing<'s> {
    /// What the zip holds, for a move into one; `None` for a move between drives.
    pub(crate) held: Option<&'s HeldByArchive<'s>>,
    /// Whether an original that holds another program's data streams stays: they didn't go along, and
    /// nobody was told (`stream_losses.rs`).
    pub(crate) keeps_streams: bool,
    /// For the delete a person asked for after a move: what may go without a date.
    pub(crate) undated: Option<&'s UndatedCheck<'s>>,
    /// A merge's Skips, which stay.
    pub(crate) skipped: &'s HashSet<AppPathBuf>,
    /// What the person agreed to unlock.
    pub(crate) locked: &'s LockedPlan,
}

/// What a move asks before anything goes: into a zip, what the zip holds, and one that leaves streams
/// behind unwarned, whether the original has any.
impl Sweep<'_> {
    /// Whether the original at `path` stays for its own streams. ❗ A stop answers yes, so ask
    /// [`Self::halts`] next.
    pub(super) async fn spares_streams_of(&self, path: &AppPath) -> bool {
        self.keeps_streams && would_lose_on_volume(self.state, &**self.volume, path).await
    }

    /// The ones among `files` that may go; the others are counted in `left`. `later`: the files
    /// whose turn comes after them.
    pub(super) async fn held_among<'f>(
        &self,
        files: &'f [AppPathBuf],
        later: &[AppPathBuf],
        left: &mut FolderLeftovers,
    ) -> Result<Cow<'f, [AppPathBuf]>, PathedVolumeError> {
        if self.held.is_none() && !self.keeps_streams {
            return Ok(Cow::Borrowed(files));
        }
        let mut going = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            if self.spares_streams_of(file).await {
                left.for_streams += 1;
                continue;
            }
            let next = files[index + 1..].iter().chain(later);
            let is_held = match self.held {
                Some(held) => held.holds_file(&**self.volume, file, next).await.at_source(file)?,
                None => true,
            };
            if is_held {
                going.push(file.clone());
            } else {
                left.not_held += 1;
            }
        }
        Ok(Cow::Owned(going))
    }

    /// Whether the folder at `dir`, whose files all went, stays for what it wears itself, counted in
    /// `left` then.
    ///
    /// Asked only now: what's in the folder doesn't depend on it, and its own tags can change while the
    /// files go.
    pub(super) async fn keeps_folder(&self, dir: &AppPath, left: &mut FolderLeftovers) -> Result<bool, Cut> {
        if let Some(held) = self.held
            && !held.holds_folder(&**self.volume, dir).await.at_source(dir)?
        {
            left.not_held += 1;
            return Ok(true);
        }
        if !self.spares_streams_of(dir).await {
            return Ok(false);
        }
        if self.halts() {
            return Err(Cut::Halted);
        }
        left.for_streams += 1;
        Ok(true)
    }
}
