//! In-memory file system volume for testing.
//!
//! Provides a fully in-memory file system that supports all Volume operations,
//! including create, delete, and list. Useful for unit and integration tests
//! without touching the real file system.
//!
//! This module is what the double holds: the store and its stand-in builders.
//! What it can be TOLD to be, the lies it tells on request, is `knobs.rs`. How it
//! then behaves as a [`Volume`] is
//! `volume_impl.rs`.

#[cfg(doc)]
use super::Volume;
use super::{
    BackendKind, ConnectionState, IndexWalk, LandedModified, NodeIdentity, SpaceInfo, StreamWritten, SupportedDates,
    UnicodeForms, VolumeError,
};
use crate::app_path::{AppPath, AppPathBuf};
use crate::entry::FileEntry;
use crate::ignore_poison::IgnorePoison;
use crate::ignore_poison::RwLockIgnorePoison;
use crate::metadata::{CarriedMetadata, ClassOutcome, MetadataCaps, MetadataClasses, MetadataReport};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

pub use attributes::AttributeWriteLie;
pub use device::InMemoryContent;
use device::{Bandwidth, Yielder};
#[cfg(any(test, feature = "testing"))]
pub use held_image::HeldImage;
use keys::{join_tail, listed_row, row_text, shown, slash};
pub use random_reader::RandomReaderLog;
pub use saves::{SavedAccess, TaggedBy};
use std::sync::atomic::{AtomicU64, Ordering};
pub use subtree_totals::{HeldAt, SubtreeTotals};

mod attributes;
mod carry_on;
mod deletes;
mod device;
#[cfg(any(test, feature = "testing"))]
mod held_image;
mod imports;
mod keys;
mod knobs;
mod links;
mod panes;
mod random_reader;
mod saves;
mod scan;
mod server;
mod subtree_totals;
#[cfg(test)]
#[path = "in_memory/subtree_totals_test.rs"]
mod subtree_totals_test;
mod transfer_holds;
mod volume_impl;
mod xattrs;

/// Entry in the in-memory file system.
#[derive(Clone)]
struct InMemoryEntry {
    metadata: FileEntry,
    /// `None` for a folder, and for a file built from a listing alone (it reads
    /// as empty).
    content: Option<InMemoryContent>,
    /// The classes `FileEntry` has no field for (the user flags and the
    /// xattrs), so the double stores and reports every class a copy carries.
    /// `created_at` and `permissions` stay on `metadata`, where a listing
    /// reads them.
    extra: CarriedMetadata,
    /// What [`Volume::node_identity`] reports: fresh for every entry created, kept
    /// across a rename, like an inode.
    node: u64,
    /// How often it was saved in place, from outside.
    saves: u64,
    /// `Some` for a symlink: what [`Volume::read_link_target`] answers, stored
    /// as given.
    link_target: Option<PathBuf>,
    /// The DOS attributes it wears (`Volume::read_attributes`).
    dos: crate::metadata::DosAttributes,
    /// Whose it is (`Volume::read_attributes`): kept across a rename, as a disk keeps it.
    owner: crate::metadata::OwnerIds,
}

impl InMemoryEntry {
    fn new(metadata: FileEntry, content: Option<InMemoryContent>) -> Self {
        /// Unique across every in-memory volume in the process, so two entries
        /// never share an identity by accident.
        static NEXT_NODE: AtomicU64 = AtomicU64::new(1);
        Self {
            metadata,
            content,
            extra: CarriedMetadata::default(),
            node: NEXT_NODE.fetch_add(1, Ordering::Relaxed),
            saves: 0,
            link_target: None,
            dos: crate::metadata::DosAttributes::NONE,
            owner: crate::metadata::OwnerIds { user: 0, group: 0 },
        }
    }

    /// What [`Volume::node_identity`] reports for this entry. A double has no birth
    /// time worth faking: `node` alone is never reused.
    fn identity(&self) -> NodeIdentity {
        NodeIdentity {
            inode: self.node,
            birth_nanos: 0,
        }
    }
}

/// An in-memory volume for testing without touching the real file system.
///
/// This implementation stores all entries in a HashMap, allowing full control
/// over the file system state for testing. It supports:
/// - Listing directories
/// - Getting single entry metadata
/// - Creating files and directories
/// - Deleting entries
/// - Stress testing with large file counts
pub struct InMemoryVolume {
    name: String,
    root: AppPathBuf,
    /// The store, keyed by app path: a name holding `\` is one name on every host.
    entries: RwLock<HashMap<AppPathBuf, InMemoryEntry>>,
    /// Configurable space info for testing. None means get_space_info returns NotSupported.
    space_info: Option<SpaceInfo>,
    /// Per-subtree space for [`Volume::get_space_info_at`], modeling a volume
    /// that spans several filesystems. The deepest matching prefix answers;
    /// a path under none of them falls back to `space_info`.
    space_info_under: Vec<(AppPathBuf, SpaceInfo)>,
    /// Per-subtree answers for [`Volume::write_access_at`], set by
    /// [`with_write_access_under`](Self::with_write_access_under). The deepest
    /// matching prefix answers; a path under none of them is `Unknown`.
    write_access_under: Vec<(AppPathBuf, super::WriteAccess)>,
    /// Lane key the operation manager uses to (de)serialize this volume against
    /// others. `None` ⇒ fall back to the root lane (the trait default), so the
    /// ~169 existing `new(...)` sites are untouched. Manager tests set it via
    /// `with_lane_key` to force same-lane (serialize) vs different-lane
    /// (parallel) behavior.
    lane_key: Option<String>,
    /// What [`Volume::supports_local_fs_access`] reports. Default `false` (a real
    /// in-memory store is not on the local FS). Archive tests that want to model a
    /// LOCAL-backed parent (so `ArchiveVolume` takes its `LocalFileSource` fast
    /// path) set it `true` via [`with_local_fs_access`](Self::with_local_fs_access);
    /// remote-backed archive tests leave it `false`.
    local_fs_access: bool,
    /// What [`Volume::routes_over_a_parent`] reports. Default `false` (a mount of
    /// its own). Set it `true` via [`routing_over_a_parent`](Self::routing_over_a_parent)
    /// to stand in for a routed backend without naming a concrete one.
    routes_over_a_parent: bool,
    /// Log of `read_range(offset, len)` calls, in order. Lets tests assert how
    /// many positioned reads a remote-archive flow issues (e.g. the
    /// central-directory tail-read strategy: one tail read, a second only if the
    /// directory exceeds the first window). See [`Self::read_range_log`].
    read_range_log: std::sync::Mutex<Vec<(u64, usize)>>,
    /// What [`Volume::read_range`] fails with instead of reading. Default `None`
    /// (positioned reads work). Set via [`Self::with_read_range_failing`].
    read_range_failure: Option<VolumeError>,
    /// What [`Volume::open_random_reader`] hands out: `None` (the default)
    /// answers `NotSupported`. Set via [`Self::with_random_readers`].
    random_readers: Option<Arc<random_reader::RandomReaders>>,
    /// When `true`, [`Volume::create_directory_errors_on_existing_dir`] reports
    /// `false`, modeling a backend that ALLOWS same-name sibling objects (MTP).
    /// The remote-archive-edit swap uses that flag to pick delete-then-rename over
    /// an atomic rename-overwrite. Default `false` (rejects collisions, like SMB /
    /// local / a plain in-memory store).
    sibling_duplicates_allowed: bool,
    /// `true` once [`Self::with_held_folders_only`] asked for it: a listing of a
    /// folder this store doesn't hold answers `NotFound`, as a disk does. Default
    /// `false`, because most tests build files without their parent folders.
    held_folders_only: bool,
    /// When `true`, [`Volume::delete`] returns an `IoError` instead of removing the
    /// entry. Lets the remote-temp-reaper test prove a best-effort reap DELETE
    /// failure never fails the surrounding edit (the edit commits via a
    /// rename-overwrite swap, which doesn't call `delete`). Default `false`.
    delete_fails: bool,
    /// How long each read chunk takes to arrive. `None` (the default) means an
    /// in-memory read completes without ever yielding, which is right for the
    /// hundreds of tests that only care about the bytes — and useless for a test
    /// that has to CATCH a transfer mid-file, because the whole file lands inside
    /// one poll. Set via [`Self::with_read_chunk_delay`] to model a stream that
    /// arrives over time, so a cancel or a pause has somewhere to land.
    read_chunk_delay: Option<std::time::Duration>,
    /// One device's throughput, shared by every read stream. `None` (the default)
    /// streams at memory speed. Set via [`Self::with_bandwidth`].
    bandwidth: Option<Arc<Bandwidth>>,
    /// The home folder when this volume stands in for the computer's own disk
    /// (`Volume::stands_in_for_own_disk`). Set via [`Self::standing_in_for_own_disk`].
    own_disk_home: Option<AppPathBuf>,
    /// Hands the caller's thread back every slice, like a device waiting on I/O.
    /// `None` (the default) never yields. Set via [`Self::with_yielding`].
    yielder: Option<Arc<Yielder>>,
    /// A total size the stored files count against, live. `None` (the default)
    /// keeps `space_info`'s fixed answer. Set via [`Self::with_capacity`].
    capacity: Option<u64>,
    /// The panes a write patches (`with_pane_patches`); `None` patches nothing.
    pane_patches: Option<panes::PanePatches>,
    /// When set, [`Volume::rename`] returns this error instead of moving the entry,
    /// and the store is left exactly as it was. The variant matters: a caller that
    /// clears the destination on ANY rename failure deletes the user's file over a
    /// transient blip, so the tests that pin "clear the way only on
    /// `AlreadyExists`" need a rename that fails some OTHER way. Default `None`.
    /// Set via [`Self::with_rename_failing`].
    rename_failure: Option<VolumeError>,
    rename_to_failing: RwLock<HashSet<AppPathBuf>>, // [`Self::set_rename_to_failing`]
    /// When `true`, [`Volume::create_directory`] returns `NotFound` for the path it
    /// was handed instead of creating it. Models a backend that can't ADDRESS the
    /// destination at all (a share answering `NotFound` for a path outside its
    /// mount), which is the one shape that makes a destination failure look
    /// exactly like a missing source. Default `false`. Set via
    /// [`Self::with_create_directory_not_found`].
    create_directory_not_found: bool,
    /// What [`Volume::composes_new_names`] reports. Default `false`; set via
    /// [`Self::with_composed_new_names`] to stand in for a share.
    composes_new_names: bool,
    /// What [`Volume::unicode_forms`] reports. Default [`UnicodeForms::TwoNames`], the truth
    /// about this store; set via [`Self::with_unicode_forms`] to stand in for a disk or a share.
    unicode_forms: UnicodeForms,
    /// What [`Volume::publishes_writes_whole`] reports, and whether
    /// `write_from_stream` honours [`WriteMode`](super::WriteMode) the way an
    /// object store does (`CreateOrReplace` replaces at the end, the old bytes
    /// readable until then). Default `false`, where a write onto an existing
    /// name refuses whatever the mode (but [`Self::with_writes_in_place`]). Set via
    /// [`Self::with_whole_publish`].
    publishes_writes_whole: bool,
    /// What [`Volume::continues_writes`] reports, and whether a write that fails
    /// mid-stream leaves its partial at the name the way a disk does. Default
    /// `false`, where a failed write leaves nothing. Set via
    /// [`Self::with_continuable_writes`].
    continues_writes: bool,
    /// What [`Volume::sync_app_at`] reports for every path. Set via
    /// [`Self::in_a_folder_of`].
    sync_app: Option<String>,
    /// What [`Volume::supports_unknown_length_writes`] reports: whether a write
    /// declared [`StreamLength::Unknown`](super::StreamLength::Unknown) runs to
    /// its stream's end. Default `false`, the trait's conservative answer, which
    /// refuses one before any I/O. Set via [`Self::with_unknown_length_writes`].
    takes_unknown_lengths: bool,
    /// What [`Volume::cut_off_write_may_land_late`] reports. Default `false`;
    /// set via [`Self::with_cut_off_writes_landing_late`].
    cut_off_writes_land_late: bool,
    /// Whether this volume renames like an object store: [`Volume::rename_work`]
    /// answers `CopyThenDelete` for every entry, and [`Volume::rename`] refuses
    /// with `NotSupported`, so a caller that forgot to ask gets caught. Default
    /// `false`. Set via [`Self::with_renames_by_copy`].
    renames_by_copy: bool,
    /// The server knobs' answers, all off by default (`in_memory/server.rs`).
    server: server::ServerAnswers,
    /// The "Change attributes" knobs, all off by default (`in_memory/attributes.rs`).
    attributes: attributes::AttributeAnswers,
    /// What [`Volume::can_hold_links`] reports, and whether
    /// [`Volume::create_symlink`] makes one. Default `false`, a store with no
    /// links. Set via [`Self::with_links`].
    holds_links: bool,
    /// When `true`, [`Volume::can_hold_links`] still claims links but
    /// [`Volume::create_symlink`] refuses, modeling a filesystem under a
    /// link-capable backend that has none (exFAT under local). Set via
    /// [`Self::with_links_refused`].
    refuses_links: bool,
    /// Every batch [`Volume::delete_files`] was handed, in order, so a test can
    /// see the sweep batched.
    delete_batches: std::sync::Mutex<Vec<usize>>,
    /// Paths whose [`Volume::is_directory`] and [`Volume::get_metadata`] fail with
    /// an `IoError` instead of answering, modeling a stat that couldn't complete
    /// (a dropped MTP session, a hung mount) rather than a path that isn't there.
    /// That distinction is the whole point: a `NotFound` is an answer, and code
    /// that turns an unanswered stat into a confident "not a directory" is what
    /// routes a folder into a destructive file-shaped branch. Set via
    /// [`Self::set_stat_failing`]. Empty by default.
    stat_failing: RwLock<HashMap<AppPathBuf, VolumeError>>,
    /// [`Self::set_unreadable_folder`]. Empty by default.
    unreadable_folders: RwLock<HashSet<AppPathBuf>>,
    /// What [`Volume::connection_state`] reports. `None` (the default) is a
    /// volume with no session at all; `Some` lets a test drive a code path gated
    /// on a live remote session without a server.
    connection_state: Option<ConnectionState>,
    /// What [`Volume::backend_kind`] reports. [`BackendKind::Local`] by default,
    /// so a double only names a transport when the code under test asks about
    /// one.
    backend_kind: BackendKind,
    /// Whether a new entry's name must be one [`Volume::namer`]'s alphabet can spell. Default
    /// `false`; set via [`Self::with_own_alphabet_only`].
    own_alphabet_only: bool,
    /// Whether rows are spelled from `/` under a root that isn't; set via [`Self::with_rows_from_slash`].
    rows_from_slash: bool,
    /// What [`Volume::metadata_caps`] reports, and what the double honors: its
    /// streams report only `reports`, a write keeps only `stores`, and
    /// `apply_metadata` keeps only `folder_stores` on a folder. Default
    /// [`Self::REFERENCE_CAPS`]; set via [`Self::with_metadata_caps`] to stand in
    /// for a backend in the loss-note matrix.
    metadata_caps: MetadataCaps,
    /// What an edited file's save meets here (`saves.rs`).
    edits: saves::Edits,
    /// Classes `write_from_stream` refuses at runtime though its caps claim
    /// them, set via [`Self::with_write_refusing`]. Empty by default.
    write_refuses: MetadataClasses,
    /// [`Volume::index_walk`] answers set by
    /// [`with_index_walk`](Self::with_index_walk), by directory path. Any other
    /// directory keeps the trait's default.
    index_walk_overrides: Vec<(AppPathBuf, IndexWalk)>,
    /// Live [`Volume::hold_for_transfer`] holds, when counting (`transfer_holds.rs`).
    transfer_holds: Option<Arc<std::sync::atomic::AtomicUsize>>,
    /// Live [`Volume::hold_same_place`] holds (`transfer_holds.rs`).
    same_place_holds: Arc<std::sync::atomic::AtomicUsize>,
    /// What [`Volume::place_now`] goes by (`transfer_holds.rs`).
    place: std::sync::Mutex<Option<transfer_holds::PlaceTold>>,
    /// What [`Volume::list_directory`] reports as every FILE's modified time,
    /// whatever [`Volume::get_metadata`] answers: an object store's upload
    /// time. `None` (the default) lists the stored time. Set via
    /// [`Self::with_listing_upload_time`].
    listing_upload_secs: Option<u64>,
    /// Whether `write_from_stream` reports the landed file's modified time
    /// ([`StreamWritten::landed_at`]). Default `false`, the answer of a
    /// backend whose listing agrees with `get_metadata`. Set via
    /// [`Self::with_landed_times_reported`].
    reports_landed_times: bool,
    /// The dates listings and `get_metadata` keep from what the entries
    /// carry; any other date is dropped on the way out. Default
    /// [`SupportedDates::ALL`]; set via [`Self::with_supported_dates`].
    listed_dates: SupportedDates,
    /// What [`Volume::supported_dates`] claims. Equal to `listed_dates` unless
    /// [`Self::with_dates_claimed_as`] made the double lie.
    claimed_dates: SupportedDates,
    /// Raw errno to inject on the next `list_directory` call. Cleared after use.
    #[cfg(feature = "playwright-e2e")]
    injected_error: std::sync::Mutex<Option<i32>>,
}

impl InMemoryVolume {
    /// Creates a new empty in-memory volume.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root: slash().to_owned(),
            entries: RwLock::new(HashMap::new()),
            space_info: None,
            space_info_under: Vec::new(),
            write_access_under: Vec::new(),
            lane_key: None,
            local_fs_access: false,
            routes_over_a_parent: false,
            read_range_log: std::sync::Mutex::new(Vec::new()),
            read_range_failure: None,
            random_readers: None,
            sibling_duplicates_allowed: false,
            held_folders_only: false,
            delete_fails: false,
            read_chunk_delay: None,
            bandwidth: None,
            own_disk_home: None,
            yielder: None,
            capacity: None,
            pane_patches: None,
            rename_failure: None,
            rename_to_failing: RwLock::new(HashSet::new()),
            create_directory_not_found: false,
            composes_new_names: false,
            unicode_forms: UnicodeForms::TwoNames,
            publishes_writes_whole: false,
            continues_writes: false,
            sync_app: None,
            takes_unknown_lengths: false,
            cut_off_writes_land_late: false,
            renames_by_copy: false,
            server: server::ServerAnswers::default(),
            attributes: attributes::AttributeAnswers::default(),
            holds_links: false,
            refuses_links: false,
            delete_batches: std::sync::Mutex::new(Vec::new()),
            stat_failing: RwLock::new(HashMap::new()),
            unreadable_folders: RwLock::new(HashSet::new()),
            connection_state: None,
            backend_kind: BackendKind::Local,
            own_alphabet_only: false,
            rows_from_slash: false,
            metadata_caps: Self::REFERENCE_CAPS,
            edits: saves::Edits::default(),
            write_refuses: MetadataClasses::NONE,
            index_walk_overrides: Vec::new(),
            transfer_holds: None,
            same_place_holds: Arc::default(),
            place: std::sync::Mutex::default(),
            listing_upload_secs: None,
            reports_landed_times: false,
            listed_dates: SupportedDates::ALL,
            claimed_dates: SupportedDates::ALL,
            #[cfg(feature = "playwright-e2e")]
            injected_error: std::sync::Mutex::new(None),
        }
    }

    /// `entry` as a listing or `get_metadata` hands it out: without the dates
    /// this double doesn't list ([`Self::with_supported_dates`]).
    fn as_listed(&self, mut entry: FileEntry) -> FileEntry {
        if !self.listed_dates.created {
            entry.created_at = None;
        }
        if !self.listed_dates.added {
            entry.added_at = None;
        }
        entry
    }

    /// Every class reported and kept, files and folders. A file's flags all
    /// wait for the landing, like local disk's: the write keeps none of them
    /// (`staged_flags` is empty), and the copy's `apply_metadata` after the
    /// rename puts them on.
    pub const REFERENCE_CAPS: MetadataCaps = MetadataCaps::ALL;

    /// What a write of `bytes` reports: every class of `carried` in
    /// [`Self::with_write_refusing`]'s set refused.
    /// With [`Self::with_landed_times_reported`], it also reports `dest`'s
    /// stored modified time, the one `get_metadata` answers.
    fn written(
        &self,
        dest: &AppPath,
        bytes: u64,
        carried: &CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> StreamWritten {
        let refused = carried.clone().restricted_to(self.write_refuses);
        let report = MetadataReport::uniform(&refused, None, ClassOutcome::Refused);
        let written = StreamWritten::with_report(bytes, &report, carried, modified);
        if !self.reports_landed_times {
            return written;
        }
        let stored = self
            .entries
            .read_ignore_poison()
            .get(&*self.normalize(dest))
            .and_then(|entry| entry.metadata.modified_at);
        written.landed_at(LandedModified::Known(stored))
    }

    /// How many paths each [`Volume::delete_files`] call carried, in order.
    pub fn delete_batches(&self) -> Vec<usize> {
        self.delete_batches.lock_ignore_poison().clone()
    }

    /// What `path`'s stat is configured to answer.
    fn stat_error_for(&self, normalized: &AppPath) -> Option<VolumeError> {
        self.stat_failing.read_ignore_poison().get(normalized).cloned()
    }

    /// The stat body behind `get_metadata` and `is_directory`: answers `f` over the
    /// entry's metadata, the same way [`Self::stat_entry_with`] does.
    fn stat_with<T>(&self, path: &AppPath, f: impl FnOnce(&FileEntry) -> T) -> Result<T, VolumeError> {
        self.stat_entry_with(path, |entry| f(&entry.metadata))
    }

    /// The one stat body behind every per-path question: answers `f` over the
    /// stored entry, `NotFound` for a missing path, and the typed `IoError` for a
    /// path under [`Self::set_stat_failing`].
    fn stat_entry_with<T>(&self, path: &AppPath, f: impl FnOnce(&InMemoryEntry) -> T) -> Result<T, VolumeError> {
        let entries = self.entries.read().map_err(|_| VolumeError::IoError {
            message: "Lock poisoned".into(),
            raw_os_error: None,
        })?;

        let normalized = self.normalize(path);
        if let Some(error) = self.stat_error_for(&normalized) {
            return Err(error);
        }

        entries
            .get(&*normalized)
            .map(f)
            .ok_or_else(|| VolumeError::NotFound(shown(&normalized)))
    }

    /// Test helper: overwrites an existing entry's `modified_at` (unix seconds), so
    /// a test can age a file into the past (or clear its mtime). Panics if the path
    /// isn't present.
    pub fn set_modified_at(&self, path: &(impl FixturePath + ?Sized), modified_at: Option<u64>) {
        self.stamp_modified(&path.fixture_path(), modified_at);
    }

    /// [`Self::set_modified_at`] for an app path, what a landing write stamps.
    fn stamp_modified(&self, path: &AppPath, modified_at: Option<u64>) {
        let normalized = self.normalize(path);
        self.entries
            .write_ignore_poison()
            .get_mut(&*normalized)
            .expect("set_modified_at: entry must exist")
            .metadata
            .modified_at = modified_at;
    }

    /// Everything the entry at `path` carries beyond its bytes and its mtime, in
    /// the shape a copy carries it: `created_at` (whole seconds) and
    /// `permissions` (`None` for 0) off the listing, the flags and xattrs off
    /// the double's own store. `None` when the path isn't present.
    pub fn carried_metadata(&self, path: &(impl FixturePath + ?Sized)) -> Option<CarriedMetadata> {
        let normalized = self.normalize(&path.fixture_path()).into_owned();
        self.entries.read_ignore_poison().get(&normalized).map(Self::carried_of)
    }

    /// Test helper: makes the existing entry at `path` carry `carried`, as a
    /// source a copy reads (`created`, `mode`, the flags, and the xattrs;
    /// `None` leaves that field as it was). Panics if the path isn't present.
    pub fn set_carried_metadata(&self, path: &(impl FixturePath + ?Sized), carried: CarriedMetadata) {
        self.store_carried_at(&path.fixture_path(), carried);
    }

    /// [`Self::set_carried_metadata`] for an app path, what a landing write keeps.
    fn store_carried_at(&self, path: &AppPath, carried: CarriedMetadata) {
        let normalized = self.normalize(path);
        let mut entries = self.entries.write_ignore_poison();
        let entry = entries
            .get_mut(&*normalized)
            .expect("set_carried_metadata: entry must exist");
        Self::store_carried(entry, carried);
    }

    /// The [`CarriedMetadata`] an entry reports.
    fn carried_of(entry: &InMemoryEntry) -> CarriedMetadata {
        CarriedMetadata {
            created: entry
                .metadata
                .created_at
                .map(|secs| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)),
            mode: (entry.metadata.permissions != 0).then_some(entry.metadata.permissions),
            flags: entry.extra.flags,
            xattrs: entry.extra.xattrs.clone(),
            other_streams: entry.extra.other_streams,
        }
    }

    /// Stores what `carried` has a value for on `entry`: the date and mode on
    /// its listing, the flags added to its own, each xattr replacing one of the
    /// same name. The reference answer of every class a destination keeps.
    fn store_carried(entry: &mut InMemoryEntry, carried: CarriedMetadata) {
        if let Some(secs) = carried
            .created
            .and_then(|created| created.duration_since(std::time::UNIX_EPOCH).ok())
        {
            entry.metadata.created_at = Some(secs.as_secs());
        }
        if let Some(mode) = carried.mode {
            entry.metadata.permissions = mode;
        }
        entry.extra.flags = entry.extra.flags | carried.flags;
        entry.extra.other_streams |= carried.other_streams;
        for xattr in carried.xattrs {
            entry.extra.xattrs.retain(|kept| kept.name != xattr.name);
            entry.extra.xattrs.push(xattr);
        }
    }

    /// Records a `read_range` call for the request-count assertions in the
    /// remote-archive source tests.
    fn record_read_range(&self, offset: u64, len: usize) {
        self.read_range_log.lock_ignore_poison().push((offset, len));
    }

    /// The `(offset, len)` of every `read_range` call so far, in order. Tests use
    /// it to pin the remote-archive byte source's request pattern.
    pub fn read_range_log(&self) -> Vec<(u64, usize)> {
        self.read_range_log.lock_ignore_poison().clone()
    }

    /// Creates an in-memory volume pre-populated with entries.
    pub fn with_entries(name: impl Into<String>, entries: Vec<FileEntry>) -> Self {
        let volume = Self::new(name);
        {
            let mut map = volume.entries.write_ignore_poison();
            for entry in entries {
                // A row's own path, as the listed-row door read it: an empty or
                // climbing row never became a `FileEntry`.
                let path = entry.path.clone();
                map.insert(path, InMemoryEntry::new(entry, None));
            }
        }
        volume
    }

    /// Creates an in-memory volume with N auto-generated files for stress testing.
    ///
    /// Generated entries:
    /// - Every 10th entry is a directory
    /// - Every 50th entry is a symlink
    /// - File sizes increase linearly
    pub fn with_file_count(name: impl Into<String>, count: usize) -> Self {
        let entries: Vec<FileEntry> = (0..count)
            .map(|i| {
                let is_dir = i % 10 == 0;
                let file_name = format!("file_{:06}.txt", i);
                FileEntry {
                    size: Some(1024 * (i as u64)),
                    modified_at: Some(1_640_000_000 + i as u64),
                    created_at: Some(1_639_000_000 + i as u64),
                    permissions: 0o644,
                    owner: "testuser".to_string(),
                    group: "staff".to_string(),
                    ..FileEntry::from_listed_text(&file_name, &format!("/{file_name}"), is_dir, i % 50 == 0)
                        .expect("a generated `file_NNNNNN.txt` is one plain name under `/`")
                }
            })
            .collect();
        Self::with_entries(name, entries)
    }

    /// Puts `data` at `path` in one step, replacing a FILE that's there: the
    /// landing of a [`with_whole_publish`](Self::with_whole_publish) write.
    /// A folder at the name is refused, as an object store's would be.
    fn replace_whole(&self, path: &AppPath, data: InMemoryContent) -> Result<(), VolumeError> {
        let normalized = self.normalize(path).into_owned();
        let mut entries = self.entries.write_ignore_poison();
        if entries
            .get(&normalized)
            .is_some_and(|entry| entry.metadata.is_directory)
        {
            return Err(VolumeError::IsADirectory(shown(&normalized)));
        }
        self.insert_file(&mut entries, normalized, data)?;
        Ok(())
    }

    fn has_a_file_at(&self, path: &AppPath) -> bool {
        let entries = self.entries.read_ignore_poison();
        let held = entries.get(&*self.normalize(path));
        held.is_some_and(|entry| !entry.metadata.is_directory)
    }

    /// What a backend does with its partial when a write in place stops: the file that was there
    /// went when the write opened it, so nothing is left at `path`.
    fn take_partial_away(&self, path: &AppPath) {
        self.entries.write_ignore_poison().remove(&*self.normalize(path));
    }

    /// Puts a fresh file holding `data` at `normalized`, dated now, replacing
    /// whatever entry is there. The caller has already decided it may.
    fn insert_file(
        &self,
        entries: &mut HashMap<AppPathBuf, InMemoryEntry>,
        normalized: AppPathBuf,
        data: InMemoryContent,
    ) -> Result<(), VolumeError> {
        self.refuse_foreign_names(&normalized)?;
        let metadata = FileEntry {
            size: Some(data.len()),
            modified_at: Some(self.now_secs()),
            created_at: Some(self.now_secs()),
            permissions: 0o644,
            owner: "testuser".to_string(),
            group: "staff".to_string(),
            ..listed_row(&normalized, false, false)?
        };
        self.touch_parent_of(entries, &normalized);
        entries.insert(normalized, InMemoryEntry::new(metadata, Some(data)));
        Ok(())
    }

    /// Gets current timestamp as seconds since Unix epoch.
    fn now_secs(&self) -> u64 {
        if let Some(frozen) = self.server.frozen_clock {
            return frozen;
        }
        // `std`'s clock panics on `wasm32-unknown-unknown`; `rt` reads the page's
        // there (`DETAILS.md` § "The browser build").
        crate::rt::wall_now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// The crossing from a `std::path` argument (the public test helpers, the
/// builders) to the store's app path: the native row door's lossless read
/// ([`AppPathBuf::from_native_row`]), so a name that isn't UTF-8 keys as its escapes.
///
/// ❗ The argument is a `std::path` value, so its separators are `std::path`'s: on Windows a
/// test's `Path::new("/dest").join("a.jpg")` is `/dest\a.jpg`, and that `\` separates, so it
/// keys as `/dest/a.jpg`. A name holding `\` (one name on every host) reaches the store only
/// through a typed `Volume` call. No-op on macOS and Linux, where `\` is never a separator.
fn app_of(path: &Path) -> Cow<'_, AppPath> {
    let slashed = path
        .to_str()
        .filter(|text| std::path::MAIN_SEPARATOR == '\\' && text.contains('\\'))
        .map(|text| PathBuf::from(text.replace('\\', "/")));
    let native = slashed.as_deref().unwrap_or(path);
    Cow::Owned(
        AppPathBuf::from_native_row(native)
            .unwrap_or_else(|why| panic!("a fixture path names a row, not {native:?}: {why}")),
    )
}

/// A path a test helper's argument names the entry by: an app path as is, or a `std::path`
/// value through [`app_of`]'s crossing, so a cell holding its paths typed (`app_path!`) needs
/// no `std::path` value just to point at an entry.
pub trait FixturePath {
    /// The path as the store keys it.
    fn fixture_path(&self) -> Cow<'_, AppPath>;
}

impl FixturePath for AppPath {
    fn fixture_path(&self) -> Cow<'_, AppPath> {
        Cow::Borrowed(self)
    }
}

impl FixturePath for AppPathBuf {
    fn fixture_path(&self) -> Cow<'_, AppPath> {
        Cow::Borrowed(self)
    }
}

impl FixturePath for Path {
    fn fixture_path(&self) -> Cow<'_, AppPath> {
        app_of(self)
    }
}

impl FixturePath for PathBuf {
    fn fixture_path(&self) -> Cow<'_, AppPath> {
        app_of(self)
    }
}
