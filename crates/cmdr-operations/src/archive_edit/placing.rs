//! What placing a local file on a server takes and says, whichever way it lands: staged
//! (`place_file.rs`), or straight onto its name on an object store (`place_whole.rs`).

use std::future::Future;
use std::ops::ControlFlow;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use super::super::state::WriteOperationState;
use super::super::transfer::original_look::OriginalLook;
use super::super::transfer::volume::label_of;
use super::super::types::{LeftoversKeptEvent, WriteOperationError};
use super::edit_error::EditError;
use super::routing::archive_and_inner;
use cmdr_archive::mutator::TailRewrite;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::metadata::{AttributeState, CarriedMetadata, DosAttributes, MetadataAsk, MetadataClasses, OwnerIds};
use cmdr_fs::volume::{GivenAccess, StreamLength, StreamWriteProgress, Unsure, Volume, VolumeError, VolumeReadStream};
use cmdr_operation_log::types::NotRollbackableReason;

/// What a remote commit reports while it uploads: bytes as they cross the
/// network, then the final swap.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RemoteCommitProgress {
    Transferring { bytes_done: u64, bytes_total: u64 },
    Finishing,
}

pub(crate) type RemoteProgressObserver = Arc<dyn Fn(RemoteCommitProgress) + Send + Sync>;

/// What [`place_local_file`](super::place_file::place_local_file) uploads, and what it may do at the destination.
pub(crate) struct Upload<'a> {
    pub(crate) local_file: &'a Path,
    /// What a lean archive edit kept of the original, so only the tail crosses the network.
    pub(super) lean: Option<TailRewrite>,
    pub(crate) lands: Lands,
    /// Why the operation can't be rolled back once this lands, noted right before the landing.
    pub(crate) note: Option<NotRollbackableReason>,
    /// What the file wears once it's there. `None` leaves it to the destination's own write, and
    /// then nothing is asked of the staged file either.
    pub(crate) wears: Option<Wears>,
    /// The file whose access list it gets before its first byte goes up, on a server that has them
    /// (`Volume::has_access_lists`): the one it replaces, or lands beside.
    pub(crate) access_of: &'a AppPath,
}

impl<'a> Upload<'a> {
    /// `local_file` whole, landing where `lands` says, wearing `wears` and the access of the file
    /// at `access_of`.
    pub(crate) fn wearing(local_file: &'a Path, lands: Lands, wears: Wears, access_of: &'a AppPath) -> Self {
        Self {
            local_file,
            lean: None,
            lands,
            note: None,
            wears: Some(wears),
            access_of,
        }
    }
}

/// Whose access list a staged file gets.
#[derive(Clone, Copy)]
pub(super) enum Access<'a> {
    /// The volume has none.
    OfItsPlace,
    /// The file's here, before a byte goes up.
    Of(&'a AppPath),
    /// Whatever a new file gets: the server can't give it the other file's.
    GivenUp,
}

impl Access<'_> {
    /// What a file has that nobody gave any.
    pub(super) fn without_asking(self) -> GivenAccess {
        GivenAccess {
            unsure: matches!(self, Self::GivenUp),
            changed_hands: false,
        }
    }
}

/// Where the upload may land.
#[derive(Clone, Copy)]
pub(crate) enum Lands {
    /// Over the file this describes, ❗ and no other: one somebody saved, moved, or deleted
    /// meanwhile stays, and the upload ends as `ArchiveChangedMeanwhile`.
    OverOriginal(OriginalLook),
    /// On a name that's free. One taken by then stays, and the upload ends as `DestinationExists`.
    OnAFreeName,
}

/// What a placed file wears, whatever the local one does.
#[derive(Clone)]
pub(crate) struct Wears {
    /// The permission bits it lands with, exactly. `None` leaves the server's default.
    pub(crate) mode: Option<u32>,
    /// Whose it is. It stays theirs as far as the server lets this account; `None` leaves it be.
    pub(crate) owner: Option<OwnerIds>,
    /// Which of [`DOS_KEPT`] it lands with, on a server that has them (SMB).
    pub(crate) dos: DosAttributes,
    /// What the upload carries beside the bytes, where the server keeps it: the creation date and
    /// the xattrs (Finder tags and comments).
    pub(crate) carried: CarriedMetadata,
}

impl Wears {
    /// Whatever the destination's own write gives it.
    pub(super) fn nothing() -> Self {
        Self {
            mode: None,
            owner: None,
            dos: DosAttributes::NONE,
            carried: CarriedMetadata::default(),
        }
    }

    /// What the staged file wears while its bytes go up, until `place_file.rs`'s `dress` puts on
    /// the rest. ❗ Its owner may always read and write it: a mode of no bits at all reads as "none
    /// given" (`cmdr_fs::metadata::routed_mode`), and the server's default would show the file to
    /// others. And it's in this account's group so far, which may not be the file's.
    pub(super) fn while_uploading(&self) -> Self {
        Self {
            mode: self.mode.map(|mode| open_to_no_new_group(mode) | 0o600),
            ..self.clone()
        }
    }
}

/// `mode` without the bits its group has and everybody else doesn't: what's left to give a group
/// the original's owner never shared the file with.
pub(crate) fn open_to_no_new_group(mode: u32) -> u32 {
    let everybodys = (mode & 0o007) << 3;
    mode & !(0o070 & !everybodys)
}

/// The DOS attributes a placed file keeps. ❌ Never Read-only: a file wearing it is no save's to
/// replace, and a temp wearing it couldn't be taken away. Archive says "changed since the last
/// backup", which a save is.
pub(super) const DOS_KEPT: DosAttributes = DosAttributes::HIDDEN.union(DosAttributes::SYSTEM);

/// What a placed file keeps of the one it replaces beside its [`AttributeState`]: read off a stream
/// on it, and only where the server keeps what it reports.
const KEPT_CLASSES: MetadataClasses = MetadataClasses::CREATED.union(MetadataClasses::XATTRS);

/// The [`KEPT_CLASSES`] of the file at `at`, as a copy off this server onto it would carry them.
/// Costs nothing where it keeps none.
pub(crate) async fn carried_by(
    volume: &dyn Volume,
    at: &AppPath,
    size: Option<u64>,
) -> Result<CarriedMetadata, VolumeError> {
    let caps = volume.metadata_caps();
    let kept = caps.reports.intersection(caps.stores).intersection(KEPT_CLASSES);
    if kept.is_empty() {
        return Ok(CarriedMetadata::default());
    }
    let ask = MetadataAsk {
        values: kept,
        outline: MetadataClasses::NONE,
    };
    let stream = volume.open_read_stream_for_copy(at, size, ask).await?;
    Ok(stream.metadata(kept))
}

/// The file that landed, as it was read under its temp name: a rename carries all of it, so no
/// later write to the name can be taken for ours.
#[derive(Clone, Copy)]
pub(crate) struct StagedFile {
    pub(crate) look: OriginalLook,
    /// `None` on a backend with no attributes to read.
    pub(crate) attributes: Option<AttributeState>,
    /// What it may not have kept of the file it replaced.
    pub(crate) unsure: Unsure,
    /// The server says it belongs to somebody else now, beside what `attributes` show.
    pub(crate) changed_hands: bool,
}

/// How placing a file ended, when nothing went wrong.
pub(crate) enum Placed {
    /// It's there, and [`Upload::wears`] asked for what landed.
    AsAsked(Box<StagedFile>),
    /// It's there, and this is all anybody knows of its access.
    Unasked(GivenAccess),
    /// The store can't give the new file the old one's access, so nothing was written. Only an
    /// object store says this (`place_whole.rs`).
    AccessWouldChange,
}

/// Tells the person that nobody knows whether `path`, which just landed on `volume`, kept who can open
/// it, or its tags. For a landing whose own answer has no place to say so: a save's has one, the
/// file's row. For a file inside a zip, that's the zip.
pub(crate) fn say_if_unsure(state: &WriteOperationState, volume: &dyn Volume, path: &AppPath, unsure: Unsure) {
    let zip = archive_and_inner(path).filter(|(_, inner)| !inner.is_empty());
    let landed = zip.as_ref().map_or(path, |(zip, _)| zip);
    if let (true, Some(name)) = (unsure.any(), label_of(landed)) {
        let notice = LeftoversKeptEvent::attributes_unsure(volume.name().to_owned(), name);
        state.scope().host().events().leftovers_kept(notice);
    }
}

/// Tells `observer` how far an upload of `total` bytes is, and the volume whether to go on.
pub(super) fn hear(
    progress: StreamWriteProgress,
    total: u64,
    state: &WriteOperationState,
    observer: Option<&RemoteProgressObserver>,
) -> ControlFlow<()> {
    let written = progress.bytes_written;
    if let Some(observer) = observer {
        if written >= total {
            observer(RemoteCommitProgress::Finishing);
        } else {
            observer(RemoteCommitProgress::Transferring {
                bytes_done: written,
                bytes_total: total,
            });
        }
    }
    if state.intent().is_cancelled() {
        ControlFlow::Break(())
    } else {
        ControlFlow::Continue(())
    }
}

/// The local file's bytes, wearing what the placed file will: its own mode and date are a working
/// copy's. A pause parks between two chunks.
pub(super) struct DressedStream {
    inner: Box<dyn VolumeReadStream>,
    wears: Wears,
    state: Arc<WriteOperationState>,
}

impl DressedStream {
    pub(super) fn over(
        inner: Box<dyn VolumeReadStream>,
        wears: Wears,
        state: &Arc<WriteOperationState>,
    ) -> Box<dyn VolumeReadStream> {
        Box::new(Self {
            inner,
            wears,
            state: Arc::clone(state),
        })
    }
}

impl VolumeReadStream for DressedStream {
    fn reads_through(&self) -> Option<cmdr_fs::volume::LaneKey> {
        self.inner.reads_through()
    }

    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            // A stop needs nothing here: the next progress callback ends the upload.
            let _ = self.state.stop_or_park_async().await;
            self.inner.next_chunk().await
        })
    }

    fn total_size(&self) -> StreamLength {
        self.inner.total_size()
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    /// The server dates the save, as it does one made on it.
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn metadata(&self, wanted: MetadataClasses) -> CarriedMetadata {
        let carried = CarriedMetadata {
            mode: self.wears.mode,
            ..self.wears.carried.clone()
        };
        carried.restricted_to(wanted)
    }
}

pub(super) fn io_op(path: &str, message: &str) -> EditError {
    EditError::Op(WriteOperationError::IoError {
        path: path.to_string(),
        message: message.to_string().into(),
    })
}
