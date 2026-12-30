//! What a copy or a move does when one item fails for good: stop, as it always did, or list the
//! item and go on with the rest.
//!
//! **Off unless the engine was built with it** ([`OperationsBuilder::carrying_on_past_failures`],
//! which nothing in the app calls), and then only for the starts that ask for it
//! (`WriteOperationState::carrying_on_like_its_engine`): copy and move. Compress, delete, a
//! synchronize run, and a rename that runs as a move stop at the first failure.
//!
//! Every route asks one question, `WriteOperationState::goes_on_without` (`state/carrying_on.rs`, which adds
//! what only the whole state knows), and every answer comes from one `match` on the typed error
//! ([`after`]). A "yes" has listed the item. The route then treats it like
//! any item left out ([`NotLanded::FAILED`]): nothing of it is in a ledger
//! of what was carried, so a move keeps it and every folder above it.
//!
//! `DETAILS.md` § "Carrying on past a file that fails" has the rules and why.
//!
//! [`OperationsBuilder::carrying_on_past_failures`]: crate::OperationsBuilder::carrying_on_past_failures

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::types::NotTransferredReason;

use super::endings::{LeftOut, NotLanded};
use super::not_sure::NotSure;
use super::stayed::Stayed;
use super::types::{
    Headed, NOT_TRANSFERRED_CAP, NotTransferred, NotTransferredItem, NotTransferredReasonCount, WriteOperationError,
    count_reasons, kind_of,
};

/// What one operation failed on and carried on past. Lives on the op state
/// (`WriteOperationState::carry_on`).
// DEFAULT-OK: stops at the first failure, and has met none.
#[derive(Debug, Default)]
pub(crate) struct CarryOn {
    on: bool,
    /// It answered "stop" once. ❗ A failure that ends the operation climbs through several folders
    /// and drivers on its way out, and none of them may take it for one of its own.
    stopping: AtomicBool,
    left_out: Mutex<LeftOutItems>,
    /// The folder the operation puts everything in, as its engine spells it.
    lands_in: OnceLock<AppPathBuf>,
    /// The places where a folder took a file's name, or a file a folder's.
    replaced: Mutex<Vec<String>>,
    broken_archive: Mutex<Option<WriteOperationError>>,
    bad_spots: Mutex<BadSpots>,
    /// The folders a scan couldn't open, by their wire paths on the source.
    uncounted: Mutex<Vec<String>>,
    pub(crate) not_sure: NotSure,
}

/// The files the source's drive couldn't read ([`WriteOperationError::SourceDamaged`]).
// DEFAULT-OK: none yet.
#[derive(Debug, Default)]
struct BadSpots {
    met: usize,
    /// How many of them since a file was last read whole.
    in_a_row: usize,
}

/// This many files in a row that the drive couldn't read is a drive that's dying, ❌ not that many bad
/// spots: the operation stops on the last of them.
pub(crate) const BAD_SPOTS_IN_A_ROW: usize = 3;

/// How many bad spots an operation had met as it began to read a file ([`CarryOn::before_a_read`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct BeforeARead(usize);

// DEFAULT-OK: nothing left out yet.
#[derive(Debug, Default)]
struct LeftOutItems {
    files: usize,
    items: Vec<NotTransferredItem>,
    /// Those `items` has no room for: the path, the files, and the reason of each, so that a folder can
    /// still take back what failed in it.
    unlisted: Vec<(Box<str>, usize, NotTransferredReason)>,
    stayed: Stayed,
}

/// Whether the wire path `path` is `folder` or something in it.
fn is_at_or_in(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || folder.ends_with('/'))
}

impl LeftOutItems {
    /// Takes every item under `folder` back, listed or only counted, and answers how many files they are.
    fn take_what_is_in(&mut self, folder: &str) -> usize {
        let is_in_it = |path: &str| path != folder && is_at_or_in(path, folder);
        let listed = self.items.extract_if(.., |item| is_in_it(&item.path));
        let listed: usize = listed.map(|item| item.files).sum();
        let unlisted = self.unlisted.extract_if(.., |(path, ..)| is_in_it(path));
        let files = listed + unlisted.map(|(_, files, _)| files).sum::<usize>();
        self.files -= files;
        files
    }

    /// How many files stayed for each reason. Added up only when somebody asks: a folder can still take
    /// back what's counted.
    fn reasons(&self) -> Vec<NotTransferredReasonCount> {
        let listed = self.items.iter().map(|item| (item.kind, item.files));
        let unlisted = self.unlisted.iter().map(|(_, files, kind)| (*kind, *files));
        count_reasons(listed.chain(unlisted))
    }
}

impl CarryOn {
    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    pub(crate) fn switch(&mut self, on: bool) {
        self.on = on;
        if on {
            self.not_sure.keep();
        }
    }

    /// Whether the operation goes on without `failed`, which is then on the list. `false`: the failure
    /// is the operation's, as it always was. `rest_allows` is what the rest of the operation says to
    /// going on, asked last and only when nothing here says no.
    pub(crate) fn goes_on_without(&self, failed: FailedItem<'_>, rest_allows: impl FnOnce() -> bool) -> bool {
        if !self.on {
            return false;
        }
        let goes_on = !self.stopping.load(Ordering::Relaxed)
            && match after(failed.error) {
                After::GoOn => true,
                After::GoOnIfOnlyTheItemLeft => failed.source == SourceLook::OnlyTheItemLeft,
                // ❗ Counted whatever the look says.
                After::GoOnIfTheDriveAnswers => self.is_one_more_bad_spot() && failed.source == SourceLook::BothAnswer,
                After::Stop => false,
            }
            && failed.at_its_place != AtItsPlace::OriginalMissing
            && !self.is_in_a_replaced(&failed.place)
            && !self.not_sure.is_unsure_of(&failed.place)
            && rest_allows();
        if !goes_on {
            return self.stop();
        }
        self.list(failed);
        true
    }

    /// `gone` had left before the operation was asked for: a Retry of just what stayed found them so.
    /// They're on its list like any that fail, or it would end as if there had been nothing else.
    pub(crate) fn already_gone(&self, gone: &Headed) {
        let path = gone.item.wire().into_owned();
        self.list(FailedItem {
            path: path.clone(),
            is_folder: false,
            files: 1,
            is_uncounted: false,
            place: gone.place.wire().into_owned(),
            headed: Some(gone.clone()),
            error: &WriteOperationError::SourceNotFound { path },
            source: SourceLook::OnlyTheItemLeft,
            at_its_place: AtItsPlace::Nothing,
        });
    }

    /// `lost` can't go where it was headed: the folder it was to land in went, or isn't a folder now
    /// (`error`). Found before anything was touched, by a Retry (`transfer/headed_folders.rs`).
    pub(crate) fn lost_its_folder(&self, lost: Headed, is_folder: bool, error: &WriteOperationError) {
        self.list(FailedItem {
            path: lost.item.wire().into_owned(),
            is_folder,
            files: 1,
            is_uncounted: is_folder,
            place: lost.place.wire().into_owned(),
            headed: Some(lost),
            error,
            source: SourceLook::NotAsked,
            at_its_place: AtItsPlace::Nothing,
        });
    }

    fn list(&self, failed: FailedItem<'_>) {
        let holds_uncounted = failed.is_folder && (failed.is_uncounted || self.holds_uncounted(&failed.path));
        let mut left_out = self.left_out.lock_ignore_poison();
        // A folder that stays whole takes along what failed in it before: a staged move can meet both.
        let inside = match failed.is_folder {
            true => left_out.take_what_is_in(&failed.path),
            false => 0,
        };
        let files = (failed.files + inside).max(1);
        left_out.files += files;
        if let (true, Some(folder)) = (failed.is_folder, &failed.headed) {
            left_out.stayed.forget_what_is_in(&folder.item);
        }
        left_out.stayed.add(failed.headed);
        let kind = kind_of(failed.error);
        if left_out.items.len() < NOT_TRANSFERRED_CAP {
            log::warn!(
                target: "copy",
                "carrying on without {}: detail={:?}",
                LogPrivate::path(&failed.path),
                failed.error.log_detail(),
            );
            left_out.items.push(NotTransferredItem {
                path: failed.path,
                is_folder: failed.is_folder,
                files,
                holds_uncounted,
                reason: failed.error.clone(),
                kind,
                original_stands: failed.at_its_place == AtItsPlace::TheOriginal,
            });
        } else {
            left_out.unlisted.push((failed.path.into(), files, kind));
        }
    }

    /// "Stop", from a route that can't even name the item the failure is about. Latched like any other
    /// (`stopping`), so no frame above lists the folder it's in instead.
    pub(crate) fn stop(&self) -> bool {
        self.stopping.store(true, Ordering::Relaxed);
        false
    }

    /// An entry of another type at `place` (its wire text) went aside for what lands there. What
    /// lands is a whole folder, over the rest of the operation, and the aside goes once it's done: so
    /// a failure in there stops the operation, which gives the person their entry back.
    pub(crate) fn note_replaced(&self, place: String) {
        if self.on {
            self.replaced.lock_ignore_poison().push(place);
        }
    }

    fn is_in_a_replaced(&self, place: &str) -> bool {
        let replaced = self.replaced.lock_ignore_poison();
        replaced.iter().any(|root| is_at_or_in(place, root))
    }

    /// The one stream an archive is read through broke with `error`, so nothing after that point can be
    /// read. The rest of the operation goes on, and it ends as this failure.
    pub(crate) fn note_broken_archive(&self, error: WriteOperationError) {
        self.broken_archive.lock_ignore_poison().get_or_insert(error);
    }

    /// The failure an operation that got through all its items still ends with
    /// ([`Self::note_broken_archive`]).
    pub(crate) fn broken_archive(&self) -> Option<WriteOperationError> {
        self.broken_archive.lock_ignore_poison().clone()
    }

    /// A scan couldn't open the folder at `path` (its wire text), so nobody knows what's in it.
    pub(crate) fn note_uncounted(&self, path: String) {
        self.uncounted.lock_ignore_poison().push(path);
    }

    /// Whether the folder at `path` is one nobody could open, or holds one.
    fn holds_uncounted(&self, path: &str) -> bool {
        let uncounted = self.uncounted.lock_ignore_poison();
        uncounted.iter().any(|folder| is_at_or_in(folder, path))
    }

    /// Asked right before a file is read, for [`Self::read_whole`].
    pub(crate) fn before_a_read(&self) -> BeforeARead {
        BeforeARead(self.bad_spots.lock_ignore_poison().met)
    }

    /// All of a file's `bytes` were read off the source, so its drive still works. ❗ Not where a bad
    /// spot came up while it was read, by another task: the file may have been read before that. Nor by
    /// one without a byte, which asked the drive nothing.
    pub(crate) fn read_whole(&self, before: BeforeARead, bytes: u64) {
        let mut bad_spots = self.bad_spots.lock_ignore_poison();
        if bytes > 0 && bad_spots.met == before.0 {
            bad_spots.in_a_row = 0;
        }
    }

    /// Whether the drive may still be fine with one more file it couldn't read.
    fn is_one_more_bad_spot(&self) -> bool {
        let mut bad_spots = self.bad_spots.lock_ignore_poison();
        bad_spots.met += 1;
        bad_spots.in_a_row += 1;
        bad_spots.in_a_row < BAD_SPOTS_IN_A_ROW
    }

    /// How many files it left out so far.
    pub(crate) fn files_left_out(&self) -> usize {
        self.left_out.lock_ignore_poison().files
    }

    /// The list for the operation's result; `None` while it has left nothing out and is sure of the rest.
    pub(crate) fn not_transferred(&self) -> Option<NotTransferred> {
        let not_sure = self.not_sure.items();
        let left_out = self.left_out.lock_ignore_poison();
        (left_out.files > 0 || !not_sure.is_empty()).then(|| {
            let reasons = left_out.reasons();
            NotTransferred {
                retry_may_help: reasons.iter().any(|count| count.reason.retry_may_help()),
                reasons,
                ..NotTransferred::of(left_out.files, left_out.items.clone(), not_sure)
            }
        })
    }

    /// The folder the operation puts everything in, and everything it left out.
    pub(crate) fn what_stayed(&self) -> Option<(AppPathBuf, Stayed)> {
        let lands_in = self.lands_in.get()?.clone();
        Some((lands_in, self.left_out.lock_ignore_poison().stayed.clone()))
    }

    /// Once everything has landed ([`Stayed::look_again`]).
    pub(crate) fn look_again_at_folders(&self, missing: impl Fn(&AppPath) -> usize) {
        self.left_out.lock_ignore_poison().stayed.look_again(missing);
    }

    /// Notes the folder the operation puts everything in, for [`Self::what_stayed`].
    pub(crate) fn note_lands_in(&self, folder: &AppPath) {
        self.lands_in.get_or_init(|| folder.to_owned());
    }
}

impl NotLanded {
    /// It failed, and the operation went on.
    pub(crate) const FAILED: Self = Self::LeftOut(LeftOut::Failed);

    /// Whether it stayed for a reason of its own, ❌ not a clash.
    pub(crate) fn has_own_reason(self) -> bool {
        self == Self::FAILED || self.reason().is_some()
    }
}

/// What a look at the source said about an item that wasn't found, or whose bytes couldn't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceLook {
    /// Nobody looked.
    NotAsked,
    /// The item is gone and the folder it was in is there: one file that left.
    OnlyTheItemLeft,
    /// The item is there, and so is the folder it's in: the drive still answers.
    BothAnswer,
    /// Anything else, no answer included.
    CantTell,
}

/// What a look at the destination said about the place a failed item was to take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtItsPlace {
    /// Nothing, as before.
    Nothing,
    /// What was there before.
    TheOriginal,
    /// It was to replace something, and that isn't there now, or nobody can tell.
    OriginalMissing,
}

impl AtItsPlace {
    /// `replaces`: whether something had the name before. `stands`: whether something has it now.
    /// `ours`: whether this operation put that there itself, a folder made before its own listing failed
    /// for one, which is ❌ nothing of the person's.
    pub(crate) fn of(replaces: bool, stands: bool, ours: bool) -> Self {
        match (replaces, stands && !ours) {
            (_, true) => Self::TheOriginal,
            (true, false) => Self::OriginalMissing,
            (false, false) => Self::Nothing,
        }
    }
}

/// One item that failed, for [`CarryOn::goes_on_without`].
pub(crate) struct FailedItem<'a> {
    /// Its wire path on the source, as the person has it.
    pub(crate) path: String,
    pub(crate) is_folder: bool,
    /// What a scan counted in a folder; 0 where nobody could count.
    pub(crate) files: usize,
    /// Nobody could count what's in the folder now, whatever a scan could.
    pub(crate) is_uncounted: bool,
    /// The wire path of the place it was to take.
    pub(crate) place: String,
    /// For a Retry of just this. `None` where nobody knows the place it was to have at the end.
    pub(crate) headed: Option<Headed>,
    pub(crate) error: &'a WriteOperationError,
    pub(crate) source: SourceLook,
    pub(crate) at_its_place: AtItsPlace,
}

/// What a failure means for the items after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// It's about this item alone.
    GoOn,
    /// It's about this item alone if the item left by itself. A source that went as a whole gives the
    /// same answer.
    GoOnIfOnlyTheItemLeft,
    /// It's about this item alone while the drive it's on still answers, and reads others. One that's
    /// dying starts the same way.
    GoOnIfTheDriveAnswers,
    /// It's about every item, or something the person has to hear about now, or nobody can tell.
    Stop,
}

/// THE decision. ❌ No wildcard: a new variant doesn't compile until someone picks its side, and the
/// side for one you aren't sure about is `Stop`. One it goes on past owes a kind of its own to
/// `types/not_transferred.rs::kind_of`.
fn after(error: &WriteOperationError) -> After {
    use WriteOperationError as E;
    match error {
        E::SourceNotFound { .. } => After::GoOnIfOnlyTheItemLeft,
        E::SourceDamaged { .. } => After::GoOnIfTheDriveAnswers,

        // One item's own: its rights, its name, its bytes, or what stands in its place.
        E::PermissionDenied { .. }
        | E::FileLocked { .. }
        | E::FileInUse { .. }
        | E::DeletePending { .. }
        | E::NameTooLong { .. }
        | E::InvalidName { .. }
        | E::DestinationExists { .. }
        | E::CantTellIfSameFile { .. }
        | E::SourceChanged { .. }
        | E::SourceInColdStorage { .. }
        | E::LinkNeedsConsent { .. }
        | E::LinksNeedDeveloperMode { .. }
        | E::SymlinkLoop { .. }
        | E::ArchiveEntryDamaged { .. } => After::GoOn,

        // The destination is full, read-only, or gone, or treats every item the same.
        E::DestinationFull { .. }
        | E::InsufficientSpace { .. }
        | E::ReadOnlyDevice { .. }
        | E::DestinationNotWritable { .. }
        | E::DestinationNotFound { .. }
        | E::DestinationNotAFolder { .. }
        | E::DestinationNotConnected { .. }
        | E::NoOverwriteGuard { .. }
        | E::LinksNotSupported { .. }
        | E::FilesTooLargeForFilesystem { .. }
        // A copy within one phone passes through this computer, and there's no room here.
        | E::NoRoomOnThisComputer { .. }
        // The source is gone.
        | E::SourceNotConnected { .. }
        | E::SourceNoLongerConnected { .. }
        | E::DeviceDisconnected { .. }
        // The server is lost for good, or refuses the connection itself.
        | E::ServerConnectionLost { .. }
        | E::DirectConnectionOff { .. }
        | E::ConnectionInterrupted { .. }
        | E::ReplySignatureRefused { .. }
        | E::SmbEncryptionRequired { .. }
        | E::SmbNegotiationInvalid { .. }
        | E::SmbEncryptionUnavailable { .. }
        // A save nobody can confirm, or an original that wouldn't go.
        | E::WriteNotConfirmed { .. }
        | E::MoveNotConfirmed { .. }
        | E::LandingNotRecorded { .. }
        | E::SourceNotRemoved { .. }
        | E::FolderStayed { .. }
        | E::ChangedWhileDisconnected { .. }
        // Something of the person's has another name now, which they have to hear about.
        | E::NewDataKeptAt { .. }
        | E::OriginalsKeptAside { .. }
        | E::NewFilesKept { .. }
        // The person stopped it.
        | E::Cancelled { .. }
        // The whole archive's, or one that asks the person for something first.
        | E::ArchiveNeedsPassword { .. }
        | E::ArchiveMissingPart { .. }
        | E::DiskImage { .. }
        | E::ArchiveTooLarge { .. }
        | E::NestedArchiveTooLarge { .. }
        | E::ArchiveChangedMeanwhile { .. }
        // Refusals of a whole start, or another operation's: none is one item's here.
        | E::SourceAlreadyAtDestination { .. }
        | E::DestinationInsideSource { .. }
        | E::LandsOnItsOwnArchive { .. }
        | E::DuplicateSourceNames { .. }
        | E::SharesItsName { .. }
        | E::ItemOutOfReach { .. }
        | E::NameOutOfReach { .. }
        | E::NamedLeavesRefused { .. }
        | E::SourcesSpanVolumes { .. }
        | E::MountedVolumeInside { .. }
        | E::HomeFolder { .. }
        | E::FoldersNotWritable { .. }
        | E::FoldersMayBeLinks { .. }
        | E::LinkLeadsBack { .. }
        | E::LinkOnMount { .. }
        | E::LinkActsOnTarget { .. }
        | E::HoldsProtected { .. }
        | E::LandsProtected { .. }
        | E::AttributesUnavailable { .. }
        | E::TrashNotSupported { .. }
        | E::TrashRefused { .. }
        | E::FolderHoldsUnlistedItems { .. }
        | E::ArchiveEntryNameRefused { .. }
        | E::ArchiveEntryNamesCollide { .. }
        | E::ArchiveTooBigToOpen { .. }
        | E::ArchiveDuplicateEntryName { .. }
        | E::ArchiveAccessWouldChange { .. }
        | E::ArchiveEncryptedEntry { .. }
        | E::ArchiveEntryUnderFile { .. }
        | E::ArchiveEntryNotFound { .. }
        // Nobody can tell whose these are. A read that the source's own drive refused has a type of its
        // own, and what these hold is the rest: a folder, a write, a share, a drive nobody could ask.
        | E::ReadError { .. }
        | E::WriteError { .. }
        | E::IoError { .. } => After::Stop,
    }
}

#[cfg(test)]
#[path = "carry_on_tests.rs"]
mod tests;
