//! Moving one entry to another name on its own volume, also where the volume has no rename for
//! it: an object store renames a small file in one call, and a folder or a big file not at all
//! (`Volume::rename_work`). There this goes file by file, each copied on the server and deleted
//! after, so nothing travels through Cmdr.
//!
//! For the entries an operation or the leftover sweep moves out of the way and back, ❌ never for
//! what a person moves: that runs through the transfer engine, with its progress and journal.
//!
//! ❗ No step replaces anything, and none deletes what it didn't copy first. So wherever a carry
//! stops, each file is whole at one of the two names (or both, when a delete was refused), and
//! [`carry_back`] from the other end gathers them again.

use std::future::Future;
use std::ops::ControlFlow;
use std::pin::Pin;

use cmdr_fs::app_path::{AppPath, AppPathBuf, ListedFolder};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{EntryKind, ServerCopyProgress, Volume, VolumeError, WriteMode};

use super::unique_name::{AppNameCandidates, RESCUE_NAME_ATTEMPTS, recovered_sibling_app, unfinished_sibling_app};

/// Who goes along with a carry that goes file by file. One that's a single rename asks nobody.
pub(crate) trait Along: Send + Sync {
    /// Asked before each file: `true` stops the carry there.
    fn stops(&self) -> bool {
        false
    }

    /// Whether `file`, read a moment ago, is one to move. One that isn't stays where it is
    /// ([`Carried::InPart`]).
    fn takes(&self, _file: &FileEntry) -> bool {
        true
    }

    /// `file` is at its new name.
    fn moved(&self, _file: &AppPath) {}
}

/// A carry nothing stops and nobody watches.
pub(crate) struct ToTheEnd;

impl Along for ToTheEnd {}

/// `None` goes along as [`ToTheEnd`] does.
impl<A: Along> Along for Option<A> {
    fn stops(&self) -> bool {
        self.as_ref().is_some_and(Along::stops)
    }

    fn takes(&self, file: &FileEntry) -> bool {
        self.as_ref().is_none_or(|along| along.takes(file))
    }

    fn moved(&self, file: &AppPath) {
        if let Some(along) = self {
            along.moved(file);
        }
    }
}

/// How a carry that didn't fail ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Carried {
    /// All of it is at the new name.
    Whole,
    /// Something stayed at the old one: it turned up there while the carry ran, or its name was
    /// taken at the new one.
    InPart,
}

/// Moves the entry at `from` to `to`, a name that must be free (`AlreadyExists` when it isn't).
///
/// # Errors
///
/// The volume's own. After one from a file-by-file carry, part of the entry may be at `to`:
/// [`carry_back`] brings it home.
pub(crate) async fn carry(
    volume: &dyn Volume,
    from: &AppPath,
    to: &AppPath,
    along: &dyn Along,
) -> Result<Carried, VolumeError> {
    match volume.rename(from, to, false).await {
        Ok(()) => return Ok(Carried::Whole),
        Err(VolumeError::NotSupported) if volume.renames_can_copy() => {}
        Err(error) => return Err(error),
    }
    match volume.get_metadata(to).await {
        Err(VolumeError::NotFound(_)) => file_by_file(volume, from, to, along).await,
        Ok(_) => Err(VolumeError::AlreadyExists(to.wire().into_owned())),
        Err(error) => Err(error),
    }
}

/// Brings what a stopped [`carry`] left at `from` back into `to`, which may hold the rest of it.
/// A name taken at `to` keeps its holder, and that file stays at `from` ([`Carried::InPart`]).
///
/// # Errors
///
/// The volume's own, with what wasn't reached still at `from`.
pub(crate) async fn carry_back(
    volume: &dyn Volume,
    from: &AppPath,
    to: &AppPath,
    along: &dyn Along,
) -> Result<Carried, VolumeError> {
    file_by_file(volume, from, to, along).await
}

async fn file_by_file(
    volume: &dyn Volume,
    from: &AppPath,
    to: &AppPath,
    along: &dyn Along,
) -> Result<Carried, VolumeError> {
    let entry = volume.get_metadata(from).await?;
    if !entry.is_directory {
        return one_file(volume, &entry, from, to, along).await;
    }
    let mut carried = Carried::Whole;
    // Top down, so each folder is at the new name before anything goes into it.
    let mut waiting: Vec<(AppPathBuf, AppPathBuf)> = vec![(from.to_owned(), to.to_owned())];
    let mut emptied: Vec<AppPathBuf> = Vec::new();
    while let Some((folder, lands)) = waiting.pop() {
        volume.create_directory_all(&lands).await?;
        for entry in volume.list_directory(&folder, None).await? {
            if along.stops() {
                return Err(VolumeError::Cancelled("stopped between two files".into()));
            }
            let lands_at = ListedFolder::new(&lands)
                .join(&entry.name)
                .map_err(|_| VolumeError::InvalidName(entry.name.shown().into_owned().into()))?;
            if EntryKind::of(&entry) == EntryKind::Directory {
                waiting.push((entry.path.as_app_path().to_owned(), lands_at));
            } else if one_file(volume, &entry, entry.path.as_app_path(), &lands_at, along).await? == Carried::InPart {
                carried = Carried::InPart;
            }
        }
        emptied.push(folder);
    }
    // Children after their parents above, so this goes bottom up. ❗ Each goes only once empty.
    for folder in emptied.iter().rev() {
        match volume.delete_directory(folder, None).await {
            // A store with no marker for a folder has none left once its last file went.
            Ok(()) | Err(VolumeError::NotFound(_)) => {}
            Err(error) if holds_something(volume, folder, &error).await => carried = Carried::InPart,
            Err(error) => return Err(error),
        }
    }
    Ok(carried)
}

/// Whether a folder's refused delete means there's something in it: by the error's class or a
/// listing, ❌ never its words.
pub(crate) async fn holds_something(volume: &dyn Volume, folder: &AppPath, error: &VolumeError) -> bool {
    matches!(error, VolumeError::HoldsUnlistedItems(_))
        || error.os_class() == Some(OsErrorClass::NotEmpty)
        || volume
            .list_directory(folder, None)
            .await
            .is_ok_and(|entries| !entries.is_empty())
}

async fn one_file(
    volume: &dyn Volume,
    entry: &FileEntry,
    from: &AppPath,
    to: &AppPath,
    along: &dyn Along,
) -> Result<Carried, VolumeError> {
    if !along.takes(entry) {
        return Ok(Carried::InPart);
    }
    let carried = move_one(volume, from, to).await?;
    if carried == Carried::Whole {
        along.moved(from);
    }
    Ok(carried)
}

async fn move_one(volume: &dyn Volume, from: &AppPath, to: &AppPath) -> Result<Carried, VolumeError> {
    match volume.rename(from, to, false).await {
        Ok(()) => return Ok(Carried::Whole),
        Err(VolumeError::AlreadyExists(_)) => return Ok(Carried::InPart),
        Err(VolumeError::NotSupported) => {}
        Err(error) => return Err(error),
    }
    // Too big for one call: a copy on the server, then a delete of what it copied.
    let size = volume.get_metadata(from).await?.size;
    match volume
        .copy_on_server(volume, from, to, WriteMode::CreateNew, &Unwatched)
        .await
    {
        Ok(_) => {}
        Err(VolumeError::AlreadyExists(_)) => return Ok(Carried::InPart),
        Err(error) => return Err(error),
    }
    let landed = volume.get_metadata(to).await?.size;
    if landed != size {
        // Ours, and made into a free name a moment ago. Left there it would hold the original's
        // name against it on the way back.
        let _ = volume.delete(to).await;
        return Err(VolumeError::IoError {
            message: format!("the copy came to {landed:?} bytes where its original has {size:?}; the original stays")
                .into(),
            raw_os_error: None,
        });
    }
    volume.delete(from).await?;
    Ok(Carried::Whole)
}

/// A server-side copy nobody watches: a carry stops between files, ❌ never inside one.
struct Unwatched;

impl ServerCopyProgress for Unwatched {
    fn advanced(&self, _done: u64, _total: u64) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }

    fn checkpoint(&self) -> Pin<Box<dyn Future<Output = ControlFlow<()>> + Send + '_>> {
        Box::pin(async { ControlFlow::Continue(()) })
    }
}

/// What an entry kept beside its name is, which its new name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Beside {
    /// Something that was already the person's: ` (recovered)`.
    Recovered,
    /// The part of a folder that landed before its run ended: ` (unfinished)`.
    Unfinished,
}

/// Moves the entry at `from` to a name of its own beside `name`, and answers which. `None` when
/// it stays at `from`: the volume refused, or every name it tried was taken.
pub(crate) async fn keep_beside(
    volume: &dyn Volume,
    from: &AppPath,
    name: &AppPath,
    beside: Beside,
    along: &dyn Along,
) -> Option<AppPathBuf> {
    let first = match beside {
        Beside::Recovered => recovered_sibling_app(name)?,
        Beside::Unfinished => unfinished_sibling_app(name)?,
    };
    let mut numbered = match beside {
        Beside::Recovered => AppNameCandidates::for_file(&first),
        Beside::Unfinished => AppNameCandidates::for_directory(&first),
    };
    let mut candidate = first.clone();
    loop {
        match carry(volume, from, &candidate, along).await {
            Ok(_) => return Some(candidate),
            Err(VolumeError::AlreadyExists(_)) if numbered.attempts() < RESCUE_NAME_ATTEMPTS => {
                candidate = numbered.current()?;
                numbered.advance();
            }
            Err(error) => {
                log::warn!(
                    target: "copy",
                    "couldn't keep {} beside its name: {}",
                    LogPrivate::path(from),
                    cmdr_fs::log_error::LogError(&error)
                );
                return None;
            }
        }
    }
}

#[cfg(test)]
#[path = "carry_tests.rs"]
pub(crate) mod tests;
