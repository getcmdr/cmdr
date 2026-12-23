//! Whether Cmdr could open the archive a compress is about to make, settled before a byte is
//! packed: the checks (`fresh_validate.rs` holds them), and what happens when it couldn't.
//!
//! The limits are the reader's, there to protect the computer's memory from crafted archives, and
//! another app may well open what's past them. So a person is asked (`../unopenable_archive.rs`),
//! and an agent's compress stops. An archive made anyway is checked less thoroughly
//! ([`Openable::reads_back_as`]), and its originals stay whatever the compress was to do with them.
//!
//! Near the limits the checks take seconds and a gigabyte, so they run off the shared threads,
//! and a cancel ends the operation without waiting for them ([`off_thread`]).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::Volume;
use tokio_util::sync::CancellationToken;

use super::super::OperationEventSink;
use super::super::state::WriteOperationState;
use super::super::types::{
    ArchiveReadLimit, AskedAboutArchive, CompressFormat, CompressSettings, ReadLimits, UnopenableArchiveAnswer,
    WriteOperationError, WriteOperationType, WriteUnopenableArchiveEvent,
};
use super::super::unique_name::AppNameCandidates;
use super::super::unopenable_archive;
use super::compress::archive_landing;
use super::edit_error::EditError;
use super::fresh_7z;
use super::fresh_plan::FreshPlan;
use super::fresh_publish::Target;
use super::fresh_validate::{ExpectedIndex, ReadsBackAs, check_entry_names, check_readable_size};
use crate::transfer::volume::failed_path_text;

/// Runs `job` on the blocking pool. A cancel answers at once: nothing is written yet, so the job
/// finishes by itself and its answer is thrown away. The job gets the cancel too, and looks at
/// it now and then, so it doesn't work on for nobody. ❗ What it answers after a cancel may be
/// anything.
pub(super) async fn off_thread<T: Send + 'static>(
    state: &Arc<WriteOperationState>,
    archive_path: &AppPath,
    job: impl FnOnce(&CancellationToken) -> T + Send + 'static,
) -> Result<T, EditError> {
    let cancel = state.backend_cancel.clone();
    let working = {
        let cancel = cancel.clone();
        state.scope().host().runtime().spawn_blocking(move || job(&cancel))
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(EditError::Cancelled),
        done = working => done.map_err(|error| {
            EditError::Op(WriteOperationError::IoError {
                path: failed_path_text(archive_path),
                message: error.to_string().into(),
            })
        }),
    }
}

/// Who a compress asks about its archive, and as which operation.
pub(super) struct Asker {
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) state: Arc<WriteOperationState>,
    pub(super) operation_id: String,
    /// Whether there's a person to ask (`unopenable_archive::may_ask`). Without one, a compress
    /// Cmdr couldn't open stops.
    pub(super) may_ask: bool,
    /// The compress was to move its originals into the archive.
    pub(super) moves_originals: bool,
}

impl Asker {
    fn question(&self, archive: &AppPath, over: OverLimit, can_make_zip: bool) -> WriteUnopenableArchiveEvent {
        WriteUnopenableArchiveEvent {
            operation_id: self.operation_id.clone(),
            operation_type: WriteOperationType::Compress,
            archive_path: failed_path_text(archive),
            limit: over.limit,
            max: over.max,
            can_make_zip,
            originals_stay: self.moves_originals,
        }
    }
}

/// What the check and the person settled about the archive.
pub(super) struct Openable {
    /// What the archive reads back as; `None` for one made though Cmdr can't open it.
    expected: Option<ExpectedIndex>,
    /// What came of asking, when it asked.
    pub(super) asked: Option<AskedAboutArchive>,
}

impl Openable {
    /// What every finished stage of `plan` has to be before it's published.
    pub(super) fn reads_back_as(&self, plan: &FreshPlan) -> ReadsBackAs<'_> {
        match &self.expected {
            Some(expected) => ReadsBackAs::Tree(expected),
            None => ReadsBackAs::EntryCount {
                entries: plan.entries.len() as u64,
                sevenz_memory_kib: fresh_7z::memory_to_read_back_kib(&plan.entries),
            },
        }
    }

    /// Whether the archive is made though Cmdr can't open it. ❗ Its originals stay then: nothing
    /// read it back in full.
    pub(super) fn made_anyway(&self) -> bool {
        self.expected.is_none()
    }
}

/// The reader's limit an archive runs into.
#[derive(Debug, Clone, Copy)]
struct OverLimit {
    limit: ArchiveReadLimit,
    max: u64,
}

/// What the check found.
enum Found {
    Opens(ExpectedIndex),
    TooBig { over: OverLimit, zip_opens: bool },
}

/// Settles whether Cmdr can open the archive of `plan`, and asks the person when it couldn't.
/// Their "Make a zip" turns `settings` and `target` into that zip's.
///
/// A name the archive can't hold ends the compress either way, so nobody is asked first only to
/// be turned down after.
pub(super) async fn settle(
    plan: &Arc<FreshPlan>,
    settings: &mut CompressSettings,
    target: &mut Target,
    asker: &Asker,
) -> Result<Openable, EditError> {
    let mut asked = None;
    loop {
        let found = {
            let plan = Arc::clone(plan);
            let (format, limits, may_ask) = (settings.format, settings.read_limits, asker.may_ask);
            off_thread(&asker.state, &target.archive_path, move |cancel| {
                look(&plan, format, limits, may_ask, cancel)
            })
            .await?
            .map_err(EditError::Op)?
        };
        let (over, zip_opens) = match found {
            Found::Opens(expected) => {
                return Ok(Openable {
                    expected: Some(expected),
                    asked,
                });
            }
            Found::TooBig { over, zip_opens } => (over, zip_opens),
        };
        // A zip's names always stay readable, so it's no stand-in for a 7z that hides them.
        let question = asker.question(&target.archive_path, over, zip_opens && !settings.encrypts_filenames());
        match unopenable_archive::ask(&asker.events, &asker.state, question).await {
            None => return Err(EditError::Cancelled),
            Some(UnopenableArchiveAnswer::MakeAnyway) => {
                return Ok(Openable {
                    expected: None,
                    asked: Some(AskedAboutArchive::MadeAnyway),
                });
            }
            Some(UnopenableArchiveAnswer::MakeZip) => {
                target.archive_path = free_zip_beside(&target.volume, &target.archive_path).await?;
                target.replace_existing = false;
                settings.format = CompressFormat::Zip;
                asked = Some(AskedAboutArchive::MadeZip {
                    path: failed_path_text(&target.archive_path),
                });
            }
        }
    }
}

/// The whole check. Blocking; its answer means nothing once `cancel` fires.
fn look(
    plan: &FreshPlan,
    format: CompressFormat,
    limits: ReadLimits,
    may_ask: bool,
    cancel: &CancellationToken,
) -> Result<Found, WriteOperationError> {
    // The size first: names would be checked again on the smaller selection anyway.
    let refused = match check_readable_size(plan, format, limits, cancel) {
        Ok(()) => {
            check_entry_names(plan, cancel)?;
            return Ok(Found::Opens(ExpectedIndex::of_plan(plan, cancel)));
        }
        Err(refused) => refused,
    };
    let WriteOperationError::ArchiveTooBigToOpen { limit, max } = refused else {
        return Err(refused);
    };
    if !may_ask {
        return Err(refused);
    }
    check_entry_names(plan, cancel)?;
    Ok(Found::TooBig {
        over: OverLimit { limit, max },
        // Only a 7z has a limit a zip hasn't.
        zip_opens: limit == ArchiveReadLimit::ListMemory
            && check_readable_size(plan, CompressFormat::Zip, limits, cancel).is_ok(),
    })
}

/// A free name for a zip beside `archive`, a 7z: `photos.7z` makes `photos.zip`, numbered while
/// that's taken in any spelling. ❌ Never a name that's in use: nobody was asked about replacing
/// it.
async fn free_zip_beside(volume: &Arc<dyn Volume>, archive: &AppPath) -> Result<AppPathBuf, EditError> {
    let no_name = || {
        EditError::Op(WriteOperationError::DestinationNotFound {
            path: failed_path_text(archive),
        })
    };
    let folder = archive.parent().ok_or_else(no_name)?;
    let name = archive.file_name().ok_or_else(no_name)?.wire().into_owned();
    // `creatable_format` read the format off this suffix.
    let stem = name.len().checked_sub(".7z".len()).and_then(|end| name.get(..end));
    let named =
        crate::wire_paths::app_child(folder, &format!("{}.zip", stem.unwrap_or(&name))).map_err(|_| no_name())?;
    let mut numbered = AppNameCandidates::for_file(&named);
    let mut candidate = named.clone();
    while numbered.attempts() <= MAX_NUMBERED {
        match archive_landing(volume.as_ref(), candidate).await {
            Ok((landing, false)) => return Ok(landing),
            Ok((_, true)) | Err(WriteOperationError::DestinationExists { .. }) => {}
            Err(refused) => return Err(EditError::Op(refused)),
        }
        candidate = numbered.current().ok_or_else(no_name)?;
        numbered.advance();
    }
    Err(EditError::Op(WriteOperationError::DestinationExists {
        path: failed_path_text(&named),
    }))
}

/// How many numbered names [`free_zip_beside`] tries.
const MAX_NUMBERED: u32 = 9_999;
