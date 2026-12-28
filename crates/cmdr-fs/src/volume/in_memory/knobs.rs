//! The knobs a test turns before or during a run: each bends what one [`Volume`]
//! method does or reports, so the double stands in for a backend that behaves
//! that way. What they set is read in `volume_impl.rs` and its siblings.

use super::super::{
    BackendKind, ConnectionState, IndexWalk, SpaceInfo, SupportedDates, UnicodeForms, VolumeError, WriteAccess,
};
#[cfg(doc)]
use super::super::{StreamWritten, Volume}; // linked from the docs of the knobs that bend them
use super::keys::shown;
use super::{FixturePath, InMemoryVolume, app_of};
use crate::app_path::AppName;
use crate::ignore_poison::RwLockIgnorePoison;
use crate::metadata::{MetadataCaps, MetadataClasses};
use std::path::PathBuf;

impl InMemoryVolume {
    /// Makes [`Volume::list_directory`] report `secs` as every file's modified
    /// time while [`Volume::get_metadata`] keeps answering the stored one, the
    /// way S3 lists `LastModified` (the upload) and HEADs `x-amz-meta-mtime`
    /// (the source's own date). Pair it with
    /// [`with_landed_times_reported`](Self::with_landed_times_reported) for a
    /// double that keeps the contract the way S3 does, or leave that off for
    /// one that breaks it.
    pub fn with_listing_upload_time(mut self, secs: u64) -> Self {
        self.listing_upload_secs = Some(secs);
        self
    }

    /// Makes `write_from_stream` report each landed file's modified time
    /// ([`StreamWritten::landed_at`]), exactly as [`Volume::get_metadata`]
    /// answers it right after.
    pub fn with_landed_times_reported(mut self) -> Self {
        self.reports_landed_times = true;
        self
    }

    /// Makes this double list only `dates` beyond the modification date, and
    /// claim exactly those through [`Volume::supported_dates`]: a volume
    /// without an added date (`SupportedDates::CREATED`, an smbfs mount) or
    /// with neither (`SupportedDates::NONE`, an S3 bucket). Entries keep what
    /// they were seeded with; the dates are dropped on the way out.
    pub fn with_supported_dates(mut self, dates: SupportedDates) -> Self {
        self.listed_dates = dates;
        self.claimed_dates = dates;
        self
    }

    /// Makes [`Volume::supported_dates`] claim `dates` whatever the listings
    /// carry: narrower than what it lists, it's a backend that fills a date it
    /// never claimed, the lie `conformance::assert_listing_dates_are_claimed`
    /// exists to catch.
    pub fn with_dates_claimed_as(mut self, dates: SupportedDates) -> Self {
        self.claimed_dates = dates;
        self
    }

    /// Makes [`Volume::connection_state`] report `state`, so this volume passes
    /// (or fails) a gate that requires a live session. Everything else stays in
    /// memory: nothing here talks to a server.
    pub fn with_connection_state(mut self, state: ConnectionState) -> Self {
        self.connection_state = Some(state);
        self
    }

    /// Makes [`Volume::backend_kind`] report `kind`, so this volume stands in for
    /// a share, a server, or a phone at a gate that dispatches on the transport.
    pub fn with_backend_kind(mut self, kind: BackendKind) -> Self {
        self.backend_kind = kind;
        self
    }

    /// Makes every new entry's path refuse, as `InvalidName`, a name the
    /// [`Volume::namer`] of this volume's kind can't spell (the other alphabet's
    /// escapes), as a real share, server, or disk does at its own boundary. The
    /// plain store keys any app spelling.
    pub fn with_own_alphabet_only(mut self) -> Self {
        self.own_alphabet_only = true;
        self
    }

    /// Makes this double keep and report only what `caps` says, so it stands in
    /// for a real backend's metadata: a class outside `caps.reports` never
    /// leaves its streams, and one outside `caps.stores` (`folder_stores` on a
    /// folder) never lands on it.
    pub fn with_metadata_caps(mut self, caps: MetadataCaps) -> Self {
        self.metadata_caps = caps;
        self
    }

    /// Makes files here open in other apps through a working copy, as on an SFTP server.
    pub fn with_working_copies(mut self) -> Self {
        self.edits.opens_by_working_copy = true;
        self
    }

    /// Makes `write_from_stream` refuse `classes` at runtime, whatever its caps
    /// claim: they never land, and the write reports them refused. Stands in
    /// for a destination that says it keeps a class and then doesn't (a NAS
    /// rejecting a creation date, a `chmod` the server refuses).
    pub fn with_write_refusing(mut self, classes: MetadataClasses) -> Self {
        self.write_refuses = classes;
        self
    }

    /// Makes [`Volume::index_walk`] answer `walk` for the directory at `dir`,
    /// so this volume stands in for a backend that keeps a tree out of its index
    /// walks (a phone's `/proc`) or names the link that is its storage (a phone's
    /// `/sdcard`). Every other directory keeps the trait's default answer.
    pub fn with_index_walk(mut self, dir: impl Into<PathBuf>, walk: IndexWalk) -> Self {
        self.index_walk_overrides.push((app_of(&dir.into()).into_owned(), walk));
        self
    }

    /// Roots this volume at `root` instead of `/`, so it can stand in for a drive
    /// mounted at a real-looking path (`/Volumes/X`, `/media/X`) in a test that
    /// exercises mount-root resolution.
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = app_of(&root.into()).into_owned();
        self
    }

    /// Makes [`Volume::list_directory`] answer the way a disk does for a folder
    /// this store doesn't hold: `NotFound` for a path it has no entry for, and
    /// `NotADirectory` for a file. The volume root always lists. Off by default:
    /// most tests list the parent of files they never gave a folder entry.
    pub fn with_held_folders_only(mut self) -> Self {
        self.held_folders_only = true;
        self
    }

    /// Makes [`Volume::create_directory_errors_on_existing_dir`] report `false`,
    /// modeling a backend that allows same-name siblings (MTP). Used by the
    /// remote-archive-edit swap tests to exercise the delete-then-rename path.
    pub fn with_sibling_duplicates_allowed(mut self) -> Self {
        self.sibling_duplicates_allowed = true;
        self
    }

    /// Makes [`Volume::delete`] fail with an `IoError`, modeling a backend that
    /// can't remove an entry. Used by the remote-temp-reaper test to prove a reap
    /// delete failure never fails or blocks the edit.
    pub fn with_delete_failing(mut self) -> Self {
        self.delete_fails = true;
        self
    }

    /// Makes every read chunk take `delay` to arrive, so a reader spends real time
    /// inside one file. That's what gives a test a window to cancel or pause a
    /// transfer MID-FILE, instead of racing a read that finishes in one poll.
    pub fn with_read_chunk_delay(mut self, delay: std::time::Duration) -> Self {
        self.read_chunk_delay = Some(delay);
        self
    }

    /// Makes [`Volume::rename`] fail with `error` and change nothing, modeling a
    /// rename that couldn't complete for a reason OTHER than a live destination:
    /// a dropped session, a server that refused, a backend with no rename at all.
    ///
    /// That distinction is the whole point. `AlreadyExists` means "something is
    /// in the way", and a caller may clear it; every other failure means the
    /// destination is none of our business, and clearing it destroys a file that
    /// was never ours to touch.
    pub fn with_rename_failing(mut self, error: VolumeError) -> Self {
        self.rename_failure = Some(error);
        self
    }

    /// Makes [`Volume::create_directory`] fail with `NotFound`, modeling a backend
    /// that can't address the path at all rather than one that tried and couldn't
    /// write. A share answers this way for a path outside its mount, and it's the
    /// case that decides whether a DESTINATION failure gets reported as a missing
    /// SOURCE.
    pub fn with_create_directory_not_found(mut self) -> Self {
        self.create_directory_not_found = true;
        self
    }

    /// Makes [`Volume::composes_new_names`] report `true`, standing in for a share
    /// whose new names go out composed. The store itself stays byte-exact, like
    /// the server behind one.
    pub fn with_composed_new_names(mut self) -> Self {
        self.composes_new_names = true;
        self
    }

    /// Makes [`Volume::unicode_forms`] report `forms`. The store itself stays byte-exact, so a
    /// test decides what the folder really holds.
    pub fn with_unicode_forms(mut self, forms: UnicodeForms) -> Self {
        self.unicode_forms = forms;
        self
    }

    /// Makes this volume an object store's double: [`Volume::publishes_writes_whole`]
    /// answers `true`, and `write_from_stream` lands its bytes only once the
    /// stream ends, replacing an existing file under `CreateOrReplace` and
    /// refusing one under `CreateNew`. A write that fails or is cancelled leaves
    /// the name exactly as it was.
    pub fn with_whole_publish(mut self) -> Self {
        self.publishes_writes_whole = true;
        self
    }

    /// Makes [`Volume::cut_off_write_may_land_late`] answer `true`, standing in
    /// for a WebDAV server: the cell itself puts the late-landing file in place.
    pub fn with_cut_off_writes_landing_late(mut self) -> Self {
        self.cut_off_writes_land_late = true;
        self
    }

    /// Makes this volume rename like an object store: every entry's
    /// [`Volume::rename_work`] is `CopyThenDelete`, and `rename` itself refuses
    /// with `NotSupported`.
    pub fn with_renames_by_copy(mut self) -> Self {
        self.renames_by_copy = true;
        self
    }

    /// Test helper: fails any `rename` whose DESTINATION is `to`, AFTER the
    /// occupancy check — a destination that refuses a rename onto a name that IS
    /// free, so a caller which clears the way and retries still can't land. The
    /// per-path twin of [`Self::with_rename_failing`], which refuses every name
    /// and so can't exercise a caller reaching for a SECOND one.
    pub fn set_rename_to_failing(&self, to: &(impl FixturePath + ?Sized)) {
        let normalized = self.normalize(&to.fixture_path()).into_owned();
        self.rename_to_failing.write_ignore_poison().insert(normalized);
    }

    /// Test helper: makes `is_directory` and `get_metadata` FAIL for `path`
    /// (typed `IoError`), rather than reporting it missing. The path keeps
    /// existing for everything else, so a test can put an unanswerable stat in
    /// front of code that has to decide what to do without one.
    pub fn set_stat_failing(&self, path: &(impl FixturePath + ?Sized)) {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        let error = VolumeError::IoError {
            message: crate::error_detail::ErrorDetail::at_path("Stat unavailable for ", shown(&normalized)),
            raw_os_error: None,
        };
        self.set_stat_answering(path, error);
    }

    /// [`Self::set_stat_failing`] with the answer of the caller's choice, such as the
    /// fault of a dropped connection.
    pub fn set_stat_answering(&self, path: &(impl FixturePath + ?Sized), error: VolumeError) {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        self.stat_failing.write_ignore_poison().insert(normalized, error);
    }

    /// Test helper: the account may not list `folder`, for a pane, a copy, or a scan, as a server or a
    /// disk says of a folder without the rights. It still stats.
    pub fn set_unreadable_folder(&self, folder: &(impl FixturePath + ?Sized)) {
        let normalized = self.normalize(&folder.fixture_path()).into_owned();
        self.unreadable_folders.write_ignore_poison().insert(normalized);
    }

    /// Every folder lists again.
    pub fn clear_unreadable_folders(&self) {
        self.unreadable_folders.write_ignore_poison().clear();
    }

    /// Every stat answers again.
    pub fn clear_stats_failing(&self) {
        self.stat_failing.write_ignore_poison().clear();
    }

    /// Makes every [`Volume::read_range`] fail with `error` while `get_metadata`
    /// still answers: `NotSupported` models a remote backend without a
    /// positioned-read primitive, anything else a transient fault mid-read. The
    /// remote archive confirm routes on both and refuses typed downstream.
    pub fn with_read_range_failing(mut self, error: VolumeError) -> Self {
        self.read_range_failure = Some(error);
        self
    }

    /// Sets the operation-manager lane key. Two `InMemoryVolume`s with the same
    /// key serialize (one lane); distinct keys run in parallel (disjoint
    /// lanes). Used by manager tests to drive the admission logic. Without it,
    /// volumes fall back to the root lane (the trait default).
    pub fn with_lane_key(mut self, key: impl Into<String>) -> Self {
        self.lane_key = Some(key.into());
        self
    }

    /// Makes this volume report `supports_local_fs_access() = true`, so an
    /// `ArchiveVolume` backed by it takes the LOCAL `LocalFileSource` path (the
    /// archive's `.zip` is assumed to be a real local file). Archive tests use it
    /// to model a local-backed parent; leave it off (default) to model a
    /// remote-backed one.
    pub fn with_local_fs_access(mut self) -> Self {
        self.local_fs_access = true;
        self
    }

    /// Makes this volume report `routes_over_a_parent() = true`, standing in for
    /// a read-only volume a route minted over some other volume's storage.
    ///
    /// The point of the stub is that it names NO concrete backend: a host's
    /// "a routed volume is not a mount" rule has to hold for the next routed
    /// backend too, and a cell written against `ArchiveVolume` or
    /// `GitPortalVolume` can't say that.
    pub fn routing_over_a_parent(mut self) -> Self {
        self.routes_over_a_parent = true;
        self
    }

    /// Makes this volume take a write of unknown length, as a disk does: it runs
    /// to the stream's end, and a full volume refuses the chunk that overfills
    /// it. What lets an engine test copy a single `.gz` onto this double in one
    /// decode; without it the double plays a destination that needs the length
    /// first (MTP, WebDAV).
    pub fn with_unknown_length_writes(mut self) -> Self {
        self.takes_unknown_lengths = true;
        self
    }

    /// Sets configurable BOUNDED space info so get_space_info() works in tests.
    pub fn with_space_info(mut self, total_bytes: u64, available_bytes: u64) -> Self {
        self.space_info = Some(SpaceInfo::bounded(total_bytes, available_bytes));
        self
    }

    /// Sets configurable UNBOUNDED space info: storage with no ceiling, where
    /// only what's stored is known (an unlimited Nextcloud account). Lets a test
    /// drive the pre-flight's "can't tell, go ahead" path with a volume that
    /// nonetheless answers.
    pub fn with_unbounded_space_info(mut self, used_bytes: u64) -> Self {
        self.space_info = Some(SpaceInfo::Unbounded { used_bytes });
        self
    }

    /// Makes [`Volume::get_space_info_at`] answer a BOUNDED figure for `under`
    /// and everything below it, modeling a second filesystem mounted there (a
    /// phone's shared storage beside its read-only system image). The volume's
    /// own figure stays whatever [`with_space_info`](Self::with_space_info) set.
    pub fn with_space_info_under(mut self, under: impl Into<PathBuf>, total_bytes: u64, available_bytes: u64) -> Self {
        self.space_info_under.push((
            app_of(&under.into()).into_owned(),
            SpaceInfo::bounded(total_bytes, available_bytes),
        ));
        self
    }

    /// Makes [`Volume::write_access_at`] answer `access` for `under` and everything
    /// below it, modeling a read-only system image or a folder this user can't
    /// write into. Every other path answers `Unknown`, as a backend with no way to
    /// ask does.
    pub fn with_write_access_under(mut self, under: impl Into<PathBuf>, access: WriteAccess) -> Self {
        self.write_access_under
            .push((app_of(&under.into()).into_owned(), access));
        self
    }

    /// Overrides the `get_metadata` / listing size of an existing file so it
    /// DISAGREES with the file's real streamed byte count, modeling a remote
    /// source whose listed size lies (a stale or racy directory entry). The
    /// content is untouched — `open_read_stream` still yields the real bytes — so
    /// a transfer that plans against the real stream lands correct bytes. Test-only.
    pub fn set_reported_size(&self, path: &(impl FixturePath + ?Sized), reported_size: u64) {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        let mut entries = self.entries.write_ignore_poison();
        if let Some(entry) = entries.get_mut(&normalized) {
            entry.metadata.size = Some(reported_size);
        }
    }

    /// Overrides the reported TYPE of an existing entry, so `is_directory`,
    /// `get_metadata`, and listings all report `is_directory` while the entry
    /// keeps holding whatever it really holds. That gap is the fault this whole
    /// area defends against: a directory answered as a file gets streamed as one
    /// and picks the destructive cleanup branch, and until now there was no way
    /// to express it in a test. Test-only.
    pub fn set_reported_type(&self, path: &(impl FixturePath + ?Sized), is_directory: bool) {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        let mut entries = self.entries.write_ignore_poison();
        if let Some(entry) = entries.get_mut(&normalized) {
            entry.metadata.is_directory = is_directory;
        }
    }

    /// Overrides the NAME an existing entry is listed under, while it stays
    /// stored (and readable) at its real path: a hostile server or device that
    /// lists an unexpected name for a file. Whatever joins a listed name onto a
    /// destination path has to refuse it rather than write outside the folder it
    /// was given (`ChildName`). Test-only. A name no row can hold (`..`, `/x`, empty)
    /// panics: since `FileEntry.name` is an `AppNameBuf`, a hostile name is refused where
    /// a listing makes its row (`FileEntry::from_listed_text`), so no walk ever meets one.
    pub fn set_reported_name(&self, path: &(impl FixturePath + ?Sized), reported_name: &str) {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        let mut entries = self.entries.write_ignore_poison();
        if let Some(entry) = entries.get_mut(&normalized) {
            entry.metadata.name = AppName::from_listed_text(reported_name)
                .unwrap_or_else(|_| panic!("set_reported_name({reported_name:?}): a row can't hold that name"))
                .into_owned();
        }
    }
}
