//! The `Volume` trait: the one abstraction every storage backend implements.
//!
//! Every filesystem operation in Cmdr goes through a `Volume`, with **paths
//! relative to the volume root**. The data types the trait exchanges live in
//! `types` (`VolumeError`, `SpaceInfo`, `CopyScanResult`, `ScanConflict`,
//! `MutationEvent`, …) and the volume ID funnel in `ids` (`local_volume_id`,
//! `smb_volume_id`, …); both are re-exported here.
//!
//! Real-storage backends (local POSIX, SMB, MTP, archive) live in the app, where
//! their `smb2` / `mtp-rs` / git / mount-detection dependencies belong. The one
//! implementation here is [`InMemoryVolume`], which needs no host at all and is
//! what a test reaches for.

use crate::app_path::{AppPath, AppPathBuf, NotAnAppPath, PathFlavor, PathKind, RelativeAppPath};
use crate::entry::FileEntry;
use crate::metadata::{
    AttributeModel, AttributeModelAnswer, AttributeRefusal, AttributeState, AttributeWriteError, AttributesUnavailable,
    CarriedMetadata, MetadataClasses, MetadataReport, OwnerIds, Unblock,
};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
/// The token a [`Volume`] method takes, for a backend that names `tokio-util` for nothing else.
pub use tokio_util::sync::CancellationToken;

/// Default volume ID for the root filesystem.
pub const DEFAULT_VOLUME_ID: &str = "root";

/// What a [`Volume`] method that asks the drive hands back.
pub type Answering<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Async trait for volume file system operations.
///
/// Implementations provide access to different storage backends:
/// - `LocalPosixVolume`: Real local file system (async via `spawn_blocking`)
/// - `InMemoryVolume`: In-memory file system for testing
/// - `MtpVolume`: MTP device storage (natively async)
/// - `SmbVolume`: SMB share storage (natively async via smb2)
///
/// All path parameters are relative to the volume root. The volume handles
/// translating these to actual storage locations.
///
/// Methods are split into two categories:
/// - **Sync**: Identity accessors and capability flags that return struct fields. No I/O.
/// - **Async**: Methods that perform I/O. Return `Pin<Box<dyn Future<Output = T> + Send + '_>>` for
///   object safety (`dyn Volume`). Implementors wrap bodies in `Box::pin(async { ... })`.
pub trait Volume: Send + Sync {
    /// Returns the display name for this volume (like "Macintosh HD", "Dropbox").
    fn name(&self) -> &str;

    /// Returns the root path of this volume: the ACTIVE mount root of the
    /// registry entry it sits in, when it sits in one.
    fn root(&self) -> &AppPath;

    /// Builds an equivalent volume rooted at `new_root`, or `None` when this
    /// backend can't change root without rebuilding its transport.
    ///
    /// One filesystem can be reached through several mount points (macOS mounts
    /// the same SMB share at `/Volumes/testshare` AND `/Volumes/testshare-1`), and they
    /// all derive one volume ID. The registry therefore tracks the SET of roots
    /// carrying an ID and keeps one of them active; when the active one dies it
    /// promotes a survivor, and this is how the promotion is carried out. See
    /// `crates/cmdr-volumes/src/registry/DETAILS.md` § "A volume ID
    /// owns a set of mount roots".
    ///
    /// Implement it wherever the root is just an addressing prefix (that's every
    /// path-addressed backend). The conservative default `None` means "leave me
    /// where I am": a backend whose session is anchored to the old root would
    /// otherwise be handed a root its transport can't serve.
    ///
    /// ❌ Never call this speculatively, to ask whether a backend CAN re-root.
    /// An implementation is allowed to commit share-scoped state to `new_root` as
    /// it builds the answer, and `SmbVolume` does exactly that: it re-points the
    /// watcher that the whole share (not any one mount) owns. Call it once, at the
    /// moment of promotion, and install what it returns.
    fn rerooted(&self, _new_root: &AppPath) -> Option<Arc<dyn Volume>> {
        None
    }

    /// This volume as one caller's path spells it: the same storage addressed at
    /// `root`, another root the registry knows for it, while the registry keeps
    /// serving the active one.
    ///
    /// For a share Windows reaches at a drive letter AND at its UNC root, where one
    /// pane can stand on each. Unlike [`rerooted`](Self::rerooted) it commits
    /// nothing: the share's watcher stays on the active root, so the answer must
    /// claim no watch coverage at its own.
    ///
    /// The default `None` means "ask me at my own root", right for a backend that
    /// reads any absolute path as the place it names.
    fn addressed_at(&self, _root: &AppPath) -> Option<Arc<dyn Volume>> {
        None
    }

    /// Tells this volume that the mount root it is anchored to is PROVEN gone and
    /// the registry had nothing live to promote it to.
    ///
    /// The counterpart to [`rerooted`](Self::rerooted): when a survivor exists the
    /// registry moves the ID there, and when none does it says so here. A backend
    /// whose transport doesn't ride the mount keeps serving either way (a direct
    /// SMB volume browses over smb2), but everything it publishes as a real
    /// filesystem path stops being openable, which is what
    /// [`paths_are_os_visible`](Self::paths_are_os_visible) answers.
    ///
    /// One-way, and the volume can't work it out for itself: nothing may PROBE a
    /// mount for liveness (a `statfs` on a wedged network mount blocks 30–120 s),
    /// so the evidence lands in the registry and is pushed from there. A mount
    /// that comes back re-registers the volume from scratch.
    ///
    /// Default no-op: a backend that reaches its storage THROUGH the mount has
    /// nothing left to answer for anyway.
    fn note_root_mount_gone(&self) {}

    /// Whether this volume was minted by a ROUTE rather than mounted: its root
    /// is a path INSIDE another volume's storage, and it maps a namespace onto
    /// it (an archive's root is the `.zip` file, a git portal's is
    /// `<worktree>/.git`).
    ///
    /// ❗ A routed volume is not a mount, and a host that treats it as one hands
    /// every path inside it to the wrong place. The host's mount lookup picks
    /// the registered volume whose root is the LONGEST ancestor of a path, so a
    /// routed volume would win that race for every path under it, and reads that
    /// belong to the disk holding the `.zip` or the repo (a drive index, an
    /// agent's file inspection) would be routed to a mount that has no index.
    ///
    /// Default `false`, so an ordinary backend says nothing. ❗ A new routed
    /// backend MUST override it to `true`: nothing else can tell, and the
    /// symptom is silent.
    ///
    /// ❌ Not the same question as a host's "could this PATH route?" predicate,
    /// and the two must not be collapsed. This one is about a volume that
    /// already exists, and answering it needs the volume. That one is lexical,
    /// asked before any volume has been resolved, so that a hot path can skip
    /// the resolve entirely. Merging them would force either a `stat` on that
    /// hot path or a downcast where only a path is in hand.
    fn routes_over_a_parent(&self) -> bool {
        false
    }

    /// The unlock seam, for a volume whose contents need a password (an
    /// encrypted archive, a restic repo). Default `None`: nothing to unlock.
    ///
    /// The host's one door to every kind of lock, so ❌ never a downcast to a
    /// concrete backend in its place. See [`PasswordLocked`].
    fn as_password_locked(&self) -> Option<&dyn PasswordLocked> {
        None
    }

    /// Returns this volume as `&dyn Any` for downcasting to a concrete
    /// backend type. Used by debug/IPC paths (for example, the SMB
    /// diagnostics dashboard) that need backend-specific state. Most
    /// implementations are one line: `fn as_any(&self) -> &dyn std::any::Any { self }`.
    fn as_any(&self) -> &dyn std::any::Any;

    /// Identifies the shared physical resource this volume contends for, so the
    /// operation manager can serialize transfers that would thrash the same
    /// device or saturate the same single transport. See [`LaneKey`].
    ///
    /// Default: the volume root. Backends override with a per-resource id so
    /// two volumes on the SAME device share a lane: `LocalPosixVolume` →
    /// mount root, `MtpVolume` → device serial (one USB pipe), `SmbVolume` →
    /// `server+port+share` id. Never parse a `volume_id` string here.
    fn lane_key(&self) -> LaneKey {
        LaneKey::new(self.root().wire().into_owned())
    }

    // ========================================
    // Required: All volumes must implement
    // ========================================

    /// Lists directory contents at the given path (relative to volume root).
    ///
    /// Returns entries sorted with directories first, then files, both alphabetically.
    /// Pass `on_progress` to receive incremental `ListingProgress` updates during the stat
    /// loop (used by the streaming listing UI and by the scan-preview/scan-for-copy paths
    /// to surface running bytes + dirs in the dialog). Pass `None` when progress isn't
    /// needed. Backends should call `on_progress` periodically, not per-entry, to avoid
    /// flooding the IPC layer.
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>>;

    /// Cancel-aware version of [`list_directory`](Self::list_directory).
    ///
    /// `cancel`, when `Some`, is consulted by backends that issue many small
    /// USB or network roundtrips inside one listing (MTP, where a 950-entry
    /// folder is 950 `GetObjectInfo` calls, and SMB, which lists a server batch
    /// of a few hundred entries per round trip). Once the token is cancelled,
    /// the backend bails between roundtrips with `VolumeError::Cancelled`
    /// instead of running to completion.
    ///
    /// Local and in-memory backends ignore the token (their listings are
    /// effectively atomic from the caller's perspective).
    ///
    /// Default impl delegates to `list_directory`, dropping the token.
    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        let _ = cancel;
        self.list_directory(path, on_progress)
    }

    /// Lists `path` for a pane listing the person opened (navigating onto it, Retry):
    /// the one read that may cost what only a person's ask justifies.
    ///
    /// Every other reader (an agent's `list_dir`, About, a size walk, a respell after a
    /// backend swap) goes through [`list_directory_with_cancel`](Self::list_directory_with_cancel).
    /// A backend whose listing dials a server or reads the Keychain answers those from what
    /// it already holds, and dials only here: a server's share list
    /// (`crates/cmdr-network/src/share_list_volume.rs`), where listing signs in
    /// to the server and #324 forbids that for anything but the person opening it.
    ///
    /// The engine's pane open calls this (`cmdr_listing`'s `list_as_stored`); a re-read of
    /// an open pane goes through [`list_directory_for_refresh`](Self::list_directory_for_refresh).
    /// Default: [`list_directory_with_cancel`](Self::list_directory_with_cancel), since for
    /// every other backend the two reads cost the same.
    fn list_directory_for_pane<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory_with_cancel(path, on_progress, cancel)
    }

    /// Lists `path` for a full re-read of an open listing (⌘R, the MCP `refresh`, a watcher
    /// rescan, a write op's top-up): each comes because the caller thinks the cache may be
    /// stale. Same entries as [`list_directory`](Self::list_directory), except where the
    /// backend's cheap listing can lag what the entry itself says; there it asks the entries
    /// most likely to lag. Today that's the Windows local disk, whose directory records hold a
    /// file another program has open for writing at its old size and modified time until that
    /// handle closes (#1387, `crates/cmdr-local/DETAILS.md` § "The Windows sibling").
    ///
    /// Default: the plain listing, no progress.
    fn list_directory_for_refresh<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, None)
    }

    /// Lists `path` the way a transfer reads it as its SOURCE: the plain listing
    /// minus entries the filesystem keeps FOR a sibling, which travel as that
    /// sibling's metadata rather than as items of their own. Today that's the
    /// AppleDouble `._name` sidecars a local FAT or exFAT volume holds on macOS
    /// (`crate::apple_double`).
    ///
    /// Every walk that copies, stamps, or sweeps a source lists through this, so
    /// they agree on what the source holds. The pane's listing doesn't: it shows
    /// what's on disk. Default: the plain listing, since no other backend keeps
    /// such entries.
    fn list_directory_as_source<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.list_directory(path, None)
    }

    /// List a directory for the BACKGROUND index scan.
    ///
    /// Same result as `list_directory_with_cancel` with no progress callback, but
    /// backends that hold a scarce serialized resource across a listing (currently
    /// MTP — one USB pipe shared with foreground nav/copy/delete) override this to
    /// release that resource between bounded units and YIELD to any pending
    /// foreground op, so a long scan of a huge folder can't starve interactive use.
    /// Backends with no such contention (local, SMB, in-memory) use the default,
    /// which is just `list_directory_with_cancel`. The scanner
    /// (`indexing::network_scanner`) calls THIS, not `list_directory`, for every
    /// directory it walks.
    ///
    /// `clock` times the listing for the walk's wedge timeout. A backend that
    /// parks the listing by its own choice (a yield point, a lock its own scan
    /// holds) pauses it around that wait, so pacing never reads as a dead
    /// device; ❌ never around a device round trip (`ScanListingClock`).
    fn list_directory_for_scan<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a CancellationToken>,
        clock: &'a ScanListingClock,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        let _ = clock;
        self.list_directory_with_cancel(path, None, cancel)
    }

    /// The most directory listings a background index walk may keep in flight on
    /// this volume at once, whatever budget the walk itself would allow.
    ///
    /// The walk paces itself (a quiet volume gets a wide budget, one the user is
    /// browsing or copying to gets one listing at a time), and this is the
    /// backend's own ceiling on top: a volume whose every listing costs something
    /// scarce on the far end says how many it can take. Read once per walk.
    ///
    /// Default: no ceiling of the backend's own (`usize::MAX`). A walk never keeps
    /// fewer than one in flight, so an answer of 0 still means one.
    fn max_concurrent_scan_listings(&self) -> usize {
        usize::MAX
    }

    /// The spelling this volume stores for `path`, when `path` names something
    /// under a spelling it doesn't store.
    ///
    /// For a path that came from somewhere other than this volume's own listings:
    /// typed, restored, a favorite, or carried over from another view of the same
    /// storage (the macOS kernel mount decomposes every name). A backend whose
    /// lookups match names byte-for-byte (SMB) misses such a path even though the
    /// thing it names is there.
    ///
    /// `Ok(Some(p))`: `p` is where `path` is, spelled the way this volume stores
    /// it, matched against real listings. `Ok(None)`: no other spelling was found,
    /// so the caller's own answer for `path` stands. `Err(AmbiguousName)`: more
    /// than one stored entry matches and none exactly, and this refuses rather than
    /// guess.
    ///
    /// ❗ **Only where a foreign path ENTERS**, ❌ never inside an operation's own
    /// calls. A resolve can't tell "another spelling of this file" from "a
    /// different file sharing its folded name, the named one having vanished",
    /// so every `Volume` call keeps meaning the exact path it's given, and a
    /// delete or overwrite never lands on a twin. Directory opens use it
    /// (`cmdr_listing::foreign_path`).
    ///
    /// Default: `Ok(None)`, for a backend with one spelling per entry, or whose
    /// own lookups already fold.
    fn find_stored_spelling<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AppPathBuf>, VolumeError>> + Send + 'a>> {
        let _ = (path, cancel);
        Box::pin(async { Ok(None) })
    }

    /// How a background index walk treats `dir`, a directory it met in a listing,
    /// with `is_symlink` set when the entry is a link to one.
    ///
    /// Default: [`IndexWalk::unless_link`], so a real directory is walked and a link
    /// never is. A backend overrides this to keep trees out of its walks (a phone's
    /// `/proc`), or to name the link that IS its storage (a phone's `/sdcard`).
    fn index_walk(&self, dir: &AppPath, is_symlink: bool) -> IndexWalk {
        let _ = dir;
        IndexWalk::unless_link(is_symlink)
    }

    /// Called by the index-scan lifecycle right before a background scan/reconcile
    /// walk starts. Lets a backend spin up scan-scoped resources that only make
    /// sense for the duration of a walk. SMB opens a small pool of extra TCP
    /// sessions here so its latency-bound listing walk isn't serialized on the one
    /// session the pane also browses through (the cold-scan bottleneck is
    /// per-connection serialization in the server, not the disks — see
    /// `smb/DETAILS.md` § "Scan-connection pool"). Paired with
    /// [`end_scan_session`](Self::end_scan_session); the pool is invisible to the
    /// scanner, which keeps calling `list_directory_for_scan`.
    ///
    /// Default no-op: most backends scan fine on their single session (MTP's one
    /// USB pipe can't parallelize; local has no session at all).
    fn begin_scan_session<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Called by the index-scan lifecycle right after a background scan/reconcile
    /// walk ends (any outcome: clean, cancel, disconnect, error). Tears down
    /// whatever [`begin_scan_session`](Self::begin_scan_session) opened, so the
    /// steady-state footprint is unchanged between scans. Idempotent. Default
    /// no-op.
    fn end_scan_session<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Gets metadata for a single path (relative to volume root).
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>>;

    /// [`get_metadata`](Self::get_metadata), ❗ asked of the backend now and never answered from
    /// memory: what decides whether a file is still the one an edit was made from, right before it's
    /// replaced (`cmdr-operations`' `OriginalLook`). Default: `get_metadata`, for every backend whose
    /// stat is a round trip. One that remembers listings (MTP) overrides it.
    fn fresh_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        self.get_metadata(path)
    }

    /// Whether [`get_metadata`](Self::get_metadata) lists the whole parent
    /// folder to answer for one item, so a handful of stats in one folder costs
    /// a handful of listings. The listing engine re-reads the folder once
    /// instead of statting several of its items. Default `false`: a backend
    /// with a real single-item stat. MTP says `true` (it has no by-name lookup).
    fn stat_lists_the_parent(&self) -> bool {
        false
    }

    /// Checks if a path exists (relative to volume root): [`presence`](Self::presence)
    /// as a plain yes/no, where "couldn't tell" is a no. The right fold for a
    /// conflict check; ❌ the wrong one wherever "no" means "deleted".
    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { self.presence(path).await.is_present() })
    }

    /// Whether a path is there, with "couldn't tell" kept apart from "not
    /// there" (relative to volume root). [`exists`](Self::exists) is this
    /// folded to a yes/no, so a backend overrides THIS, ❌ not `exists`.
    ///
    /// Defaults to [`Presence::of`] on [`get_metadata`](Self::get_metadata):
    /// only `NotFound` is [`Presence::Absent`]. ❗ A refusal is
    /// [`Presence::Unknown`], ❌ never `Absent`: a folder the account may not
    /// read is still there, and the pane's deleted-folder walk-up reads
    /// "absent" as "deleted" (#1018). Override when the backend can answer
    /// more cheaply (a bare protocol `stat`, an in-memory index) or when its
    /// truth differs: `LocalPosixVolume` uses `symlink_metadata`, because a
    /// BROKEN symlink is still a thing on disk the user can see and delete.
    fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
        Box::pin(async move { Presence::of(&self.get_metadata(path).await) })
    }

    /// Checks if a path is a directory.
    /// Returns Ok(true) if directory, Ok(false) if file, Err if path doesn't exist.
    ///
    /// Defaults to the directory bit off [`get_metadata`](Self::get_metadata).
    /// Same reasons to override as [`presence`](Self::presence).
    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.get_metadata(path).await.map(|entry| entry.is_directory) })
    }

    /// What the entry at `path` is, with a link reported AS a link.
    ///
    /// Ask this, ❌ never [`is_directory`](Self::is_directory), before
    /// descending into, merging with, or recursively deleting a path: whether
    /// `is_directory` follows a link differs by backend, and following one walks
    /// out of the tree the user selected.
    ///
    /// Defaults to [`EntryKind::of`] on [`get_metadata`](Self::get_metadata),
    /// which is right for any backend whose metadata sets `is_symlink`, and for
    /// every backend with no links at all. Override when the stat underneath
    /// follows links, or when a bare `lstat` is cheaper than full metadata.
    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.get_metadata(path).await.map(|entry| EntryKind::of(&entry)) })
    }

    /// Whether [`entry_kind`](Self::entry_kind) can tell a link from a folder here.
    ///
    /// `true` for a backend that reads links itself, or whose protocol has none. A server can be too old to say, or one nobody
    /// measured, and then a walk that removes things may go through
    /// one: the caller owes the person that warning before it starts.
    ///
    /// # Errors
    ///
    /// The server couldn't be asked. ❌ Never read that as either answer.
    fn tells_links_apart<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>>;

    /// The first of `picked` that may be a link to a folder beside it after all, where
    /// [`entry_kind`](Self::entry_kind) says "folder": the server lists the two as one and the same
    /// folder and names neither as the link. `None` for every backend whose
    /// `entry_kind` settles that by itself.
    ///
    /// # Errors
    ///
    /// The server couldn't be asked. ❌ Never read that as "none".
    fn undecided_folder<'a>(
        &'a self,
        picked: &'a [AppPathBuf],
        go: FoldersGo,
    ) -> Pin<Box<dyn Future<Output = Result<Option<FolderTwins>, VolumeError>> + Send + 'a>>;

    /// The target of the symlink at `path`, exactly as stored and ❌ never
    /// resolved or followed, or `Ok(None)` when something other than a link sits
    /// there.
    ///
    /// The source half of carrying a link across volumes. Default: `NotSupported`,
    /// which the copy engine reads as "this backend can't say", so the link takes
    /// the older route: streaming what it points at, or a counted skip where
    /// the source has no bytes for it.
    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// What `<path>/..` names on this volume, for a `..` typed or pasted after a
    /// name (`/x/link/../y`; the app's typed-path resolver asks it once per such
    /// `..`, at the input boundary).
    ///
    /// Default: the lexical parent ([`dot_dot::lexical_parent`]), right for every
    /// backend with no links, and for Windows, where Win32 resolves `..` by text
    /// before the filesystem sees it. A backend whose OS resolves `..` physically
    /// (the local POSIX disk, SFTP) overrides it with
    /// [`dot_dot::parent_across_links`]: the link TARGET's parent when the last name
    /// is a symlink. ❗ A name that doesn't exist is no link, so a typed path with a
    /// missing folder still reaches its nearest existing ancestor.
    fn parent_for_dot_dot<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AppPathBuf, VolumeError>> + Send + 'a>> {
        Box::pin(async move { Ok(dot_dot::lexical_parent(path)) })
    }

    /// Whether this volume's listings may lack items it can't know of: an archive that was cut off
    /// lists what came before the cut, and nothing says what followed. ❗ An item it doesn't list
    /// isn't known to be missing then, so a synchronize run never removes one for that
    /// (`cmdr-sync`'s walk). Asked after a listing, which it costs no more than.
    fn listings_end_early<'a>(&'a self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

    /// Whether this backend knows how to make a symlink at all. A cheap gate, so a
    /// copy onto a share with no links pays no round trip to find out; the
    /// filesystem under `path` still has the last word (a local exFAT drive refuses),
    /// which is why the engine proves it once per operation before relying on it.
    fn can_hold_links(&self) -> bool {
        false
    }

    /// Whether the links this volume lists are a stranger's, so a copy makes them only
    /// after every file and folder of the whole operation is in place, and nothing it does
    /// goes through one. An archive says so: a link in one, and a file of the same archive
    /// behind it, is how an extract gets to write outside its folder (CVE-2025-55188).
    ///
    /// `true` promises that a link has no bytes here: reading one is
    /// [`VolumeError::NoContent`], ❌ never its target's text.
    fn links_land_last(&self) -> bool;

    /// Which of `paths` are links here, for a copy that sets them aside before it starts
    /// ([`links_land_last`](Self::links_land_last)). One that can't be told is left out of
    /// the answer, and its own read says why.
    fn links_among<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<AppPathBuf>> + Send + 'a>> {
        Box::pin(async move {
            let mut links = Vec::new();
            for path in paths {
                if matches!(self.entry_kind(path).await, Ok(EntryKind::Symlink)) {
                    links.push(path.clone());
                }
            }
            links
        })
    }

    /// Makes `path` a symlink holding `target` VERBATIM: never resolved, rebased,
    /// or checked, whether it points at nothing, or out of the volume.
    ///
    /// Refuses an occupied `path` with `AlreadyExists`, like
    /// [`create_file`](Self::create_file). `NotSupported` means this destination
    /// can't hold the link, which the engine counts as a skip. Default:
    /// `NotSupported`.
    fn create_symlink<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a Path,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let _ = (path, target);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Which filesystem node sits at `path`, the link itself when it's a link, or
    /// `Ok(None)` when the backend can't say.
    ///
    /// A rollback asks it before moving a trashed item back, so a stranger that
    /// later took the item's name in the Trash stays there ([`NodeIdentity`]).
    /// `Ok(None)` is the honest answer for a protocol with no stable node ids, and
    /// ❗ proves nothing: a caller about to remove something treats it as a stranger.
    fn node_identity<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<NodeIdentity>, VolumeError>> + Send + 'a>>;

    /// Which node a walk reaches at `path`, following every link on the way,
    /// the last name's included, or `None` when the backend can't say (or the
    /// path can't be read).
    ///
    /// The copy engine asks it before following a link into a folder: a link
    /// whose folder is one the walk is already inside makes the tree endless
    /// (ERR-BGEKC). `None` leaves such a link followed, the
    /// honest answer for a backend whose links never reach the engine as links;
    /// the local backends answer with one `stat` ([`crate::file_identity::FileId::at`]).
    fn reached_node<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<crate::file_identity::FileId>> + Send + 'a>>;

    /// Where `path` really is: every link on the way followed, the last name's
    /// included, as this volume spells it.
    ///
    /// Asked before something is removed or left out because of where a link leads:
    /// by [`link_walk::descend_into`] where [`reached_node`](Self::reached_node) has no
    /// answer, and by a synchronize run, which must not remove the very thing a link
    /// leads to. A place above the volume's root answers the root, which it holds.
    ///
    /// No default: [`RealPath::CantSay`] is an answer a backend gives on purpose.
    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = RealPath> + Send + 'a>>;

    // ========================================
    // E2E test support (feature-gated)
    // ========================================

    /// Injects an error that will be returned by the next `list_directory` call.
    /// After the error is returned once, subsequent calls work normally (enables testing retry).
    /// Only available in E2E builds. Default is no-op.
    #[cfg(feature = "playwright-e2e")]
    fn inject_error(&self, _errno: i32) {
        // No-op for volumes that don't support error injection
    }

    // ========================================
    // Optional: Default to NotSupported
    // ========================================

    /// Creates a file with the given content.
    ///
    /// **Strict contract: must NOT clobber.** If `path` already exists, return
    /// `VolumeError::AlreadyExists` and leave the existing file untouched; ❌
    /// never truncate it. The New File command hands a user-typed name straight
    /// here and renders the refusal as "that name is taken", so a backend that
    /// overwrote instead would silently empty a file the user only meant to
    /// name, and the command would report success. Reach for the atomic
    /// primitive rather than a stat-then-write (`create_new(true)`, SMB's
    /// `FileCreate` disposition), so there's no TOCTOU window either.
    ///
    /// **A shared conformance assertion enforces this**, not the wording above:
    /// every backend that implements `create_file` runs
    /// `conformance::assert_create_file_refuses_to_clobber` (test builds only).
    ///
    /// Default: `NotSupported`.
    fn create_file<'a>(
        &'a self,
        path: &'a AppPath,
        content: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let _ = (path, content);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Creates a directory.
    fn create_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Recursively creates `path` and any missing ancestor directories, like
    /// `mkdir -p`. Idempotent: a path (or ancestor) that already exists is a
    /// no-op, so re-running against an existing destination succeeds.
    ///
    /// This is the volume-aware transfer pipelines' destination gate: a copy or
    /// move into a not-yet-existing folder creates it on EVERY backend (local,
    /// SMB, MTP, in-memory), matching the local-FS `ensure_destination_dir`.
    ///
    /// The default walks `path`'s ancestors leaf→root, stopping at the first one
    /// that leads to a directory (or at the volume root), then creates the
    /// missing ones shallowest-first via `create_directory`. Probing per ancestor
    /// before creating means it never calls `create_directory` on a dir that's
    /// already there, so backends whose `create_directory` can't signal a
    /// collision (`MtpVolume`, `create_directory_errors_on_existing_dir() ==
    /// false`) never make a duplicate sibling. An `AlreadyExists` from
    /// `create_directory` (a concurrent op won a race) is also treated as
    /// success. These are network/IPC round-trips, so the leaf-first walk keeps
    /// them minimal: when the parent already exists (the common "new folder name
    /// under an existing dir" case), it's one probe plus one `create_directory`.
    ///
    /// Backends override only if they have a cheaper native recursive mkdir;
    /// SMB and MTP don't, so the per-component loop is the right shape there.
    ///
    /// **A file in the way is refused, by name.** A path that exists and doesn't
    /// lead to a directory (a file, or a link to anything but a folder), at
    /// `path` itself or at an ancestor, answers [`VolumeError::NotADirectory`]
    /// carrying the path of the thing in the way, and nothing is created. ❌
    /// Never `Ok(AlreadyExisted)` for it, and ❌ never the `NotFound` of the
    /// level below it. A link that leads to a folder IS a folder here, and the
    /// walk creates through it. Every mutable backend runs
    /// `conformance::assert_create_directory_all_refuses_a_file_in_the_way`, and
    /// the ones with links run
    /// `conformance::assert_create_directory_all_goes_through_a_link_to_a_folder`.
    /// Why a link is fine here and not in a merge: `mkdir_all.rs` § "A link to a
    /// folder is a folder".
    ///
    /// Reports whether the LEAF was created here or was already there
    /// ([`DirectoryCreation`]). An overriding backend MUST answer that honestly:
    /// the transfer driver skips its per-file destination conflict probe on a
    /// `Created` answer, so a backend that claims to have created a directory it
    /// merely found would turn "would have prompted" into "overwrote". When in
    /// doubt, answer `AlreadyExisted`.
    ///
    /// **A shared conformance assertion enforces the dangerous direction**: every
    /// backend runs
    /// `conformance::assert_create_directory_all_reports_an_existing_dir_honestly`
    /// (test builds only). Answering `AlreadyExisted` for a leaf it did create is
    /// merely slower, so that direction stays unpinned.
    fn create_directory_all<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<DirectoryCreation, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            // Collect the missing ancestors, walking leaf→root until we reach
            // one that already exists (or run out). A component with no
            // filename (the volume root `/`, an empty path, or `.`) has nothing to
            // create above it — the root always exists — so it stops the walk.
            // ❗ "Exists" has to mean "leads to a directory": a bare `exists()`
            // stops at a FILE just as happily, and the walk then answers
            // `AlreadyExisted` for it or fails one level below it.
            let mut missing: Vec<AppPathBuf> = Vec::new();
            let mut next = Some(path);
            while let Some(ancestor) = next {
                if crate::app_path::PathArithmetic::file_name(ancestor).is_none() {
                    break;
                }
                match mkdir_all::volume_path_leads_to(self, ancestor).await {
                    LeadsTo::Directory => break,
                    LeadsTo::NotADirectory => return Err(VolumeError::NotADirectory(ancestor.wire().into_owned())),
                    LeadsTo::Nothing => missing.push(ancestor.to_owned()),
                }
                next = crate::app_path::PathArithmetic::parent(ancestor);
            }

            // `ancestors()` yields leaf→root, so `missing[0]` is the leaf and
            // creating shallowest-first means the leaf goes last: a child can't
            // be created before its parent.
            let mut leaf = DirectoryCreation::AlreadyExisted;
            for (index, dir) in missing.iter().enumerate().rev() {
                match self.create_directory(dir).await {
                    Ok(()) => {
                        if index == 0 {
                            leaf = DirectoryCreation::Created;
                        }
                    }
                    // A concurrent op created it between our probe and this call.
                    // Treat as success to keep the create idempotent — but NOT as
                    // ours: somebody else's directory may already have something
                    // in it. And only a DIRECTORY is success: what won the race
                    // can be a file.
                    Err(VolumeError::AlreadyExists(_)) => {
                        if mkdir_all::volume_path_leads_to(self, dir).await == LeadsTo::NotADirectory {
                            return Err(VolumeError::NotADirectory(dir.wire().into_owned()));
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(leaf)
        })
    }

    /// Puts `carried` and `modified` on the file or folder at `path`, which has
    /// already landed under its final name, at the finest precision the
    /// backend keeps (whole seconds on most).
    ///
    /// Two callers, one body: the cross-volume copy calls it on every FOLDER it
    /// created once that folder's contents have landed (writing a child bumps
    /// its folder's date), and on a FILE right after its landing rename for the
    /// part of its metadata that would have refused that rename
    /// ([`CarriedMetadata::after_landing`]: Locked, with the rest of its flags).
    /// Everything else a file
    /// carries travels on its write (`write_from_stream` asks
    /// [`VolumeReadStream::metadata`] and reads
    /// [`VolumeReadStream::modified_at`]). A routed mode is folded
    /// ([`crate::metadata::routed_mode`]), never put on as is.
    ///
    /// Total, like the host helper it usually wraps: every class reports
    /// `Kept`, `Refused`, `NotApplicable`, or `Absent`, and nothing here fails
    /// a copy. The contract:
    /// `crates/cmdr-operations/src/transfer/volume/DETAILS.md`
    /// § "Copies keep the source's metadata".
    ///
    /// **Shared conformance assertions enforce it**: every backend that
    /// implements it runs `conformance::assert_apply_metadata_dates_a_folder`
    /// and `conformance::assert_apply_metadata_keeps` (test builds only).
    ///
    /// Default: `NotApplicable` for every class handed in
    /// ([`MetadataReport::none_applicable`]), for a store with no folder date
    /// to set (S3's prefixes, an MTP device, WebDAV) or no way to set one
    /// (ADB's sync protocol), and for every read-only backend.
    fn apply_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        carried: &'a CarriedMetadata,
        modified: Option<std::time::SystemTime>,
    ) -> Pin<Box<dyn Future<Output = MetadataReport> + Send + 'a>> {
        let _ = path;
        Box::pin(async move { MetadataReport::none_applicable(carried, modified) })
    }

    /// What the FOLDER at `path` carries beyond its listing entry, restricted
    /// to `wanted`: the one read a copy spends on a source folder, since a
    /// folder has no stream to ask ([`VolumeReadStream::metadata`] is a file's).
    /// The copy calls it once per folder it created, when it stamps that
    /// folder's metadata, and merges the answer with the listing's dates.
    ///
    /// Default: empty, with no I/O, which is every backend whose listing entry
    /// already says all it knows. The archive answers from its index: a
    /// Finder-made zip's `__MACOSX` sidecar or a tar's pax records.
    fn folder_metadata<'a>(
        &'a self,
        path: &'a AppPath,
        wanted: MetadataClasses,
    ) -> Pin<Box<dyn Future<Output = CarriedMetadata> + Send + 'a>> {
        let _ = (path, wanted);
        Box::pin(async { CarriedMetadata::default() })
    }

    /// Clears what makes the item at `path` refuse its own removal, a removal
    /// that was just refused: what a copy put on it from its source (Locked, a
    /// `deny delete` ACL, SMB's Read-only). Never follows a symlink.
    ///
    /// ❗ Only a reversal calls it, on an item it already verified as the
    /// operation's own (invariant 9 in the app's `transfer/volume/DETAILS.md` §
    /// "Copies keep the source's metadata").
    /// The user's own delete never does: unlocking is not a delete's business.
    /// [`Unblock::Cleared`] says to try the removal again; what it hands back is
    /// what a landing would put back, and a reversal drops it.
    ///
    /// Default [`Unblock::NothingToClear`], with no I/O: a backend whose items
    /// can't wear a blocker.
    fn clear_blockers<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Unblock> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Unblock::NothingToClear })
    }

    /// Deletes a single file or **empty** directory.
    ///
    /// **Strict contract: must NOT recurse.** If `path` is a non-empty directory,
    /// the implementation must return an error (typically `VolumeError::IoError`
    /// with errno `ENOTEMPTY` or equivalent), not silently delete the contents.
    /// The conflict resolver and several callers rely on this: `apply_volume_conflict_resolution`
    /// uses `is_directory` + skip-delete to enforce "Overwrite means merge for dirs"
    /// architecturally, but other call sites (rollback, partial-file cleanup) assume
    /// they only ever delete one node at a time and would over-delete if this contract
    /// loosened. The same-volume move's source cleanup goes further and treats the
    /// refusal AS the guarantee: a level still holding a child the user chose to
    /// Skip survives only because its delete fails.
    ///
    /// **A shared conformance assertion enforces this**, not the wording above:
    /// every backend's suite runs
    /// `conformance::assert_delete_leaves_a_non_empty_dir_intact` (test builds
    /// only). A backend that recurses fails it.
    ///
    /// For recursive deletes, callers should walk the tree themselves and call
    /// `delete` per leaf. See `remove_tree` in
    /// `crates/cmdr-operations/src/transfer/volume/cleanup.rs`.
    ///
    /// Default: `NotSupported`.
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Cancel-aware version of [`delete`](Self::delete).
    ///
    /// MTP overrides this to thread the token through to mtp-rs's
    /// `delete_with_cancel`, which bails before issuing the `DeleteObject` PTP
    /// request once the token is cancelled, and through the per-handle
    /// `GetObjectInfo` roundtrips of the directory listing it takes on the way.
    ///
    /// Default impl delegates to `delete`, dropping the token.
    fn delete_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let _ = cancel;
        self.delete(path)
    }

    /// Deletes the **empty directory** at `path`, for a caller that knows it
    /// walked a directory there (a delete walk's folders, a move's source
    /// sweep, a tree removal). Same no-recursion contract as
    /// [`delete`](Self::delete).
    ///
    /// ❗ **A file, or a link, at the name stays, and the answer is `NotFound`**:
    /// the caller listed a folder there a while ago, so whatever took its name
    /// since is something nobody selected. An object store adds a second way in:
    /// `notes` can sit beside `notes/…`, and a folder with no marker is gone the
    /// moment its last child is (S3, `crates/cmdr-s3/DETAILS.md` § "Folders,
    /// delete, and rename"). Prefer the verb that can't take a file (`rmdir`)
    /// to a look first. `conformance::assert_delete_directory_never_takes_a_file`.
    ///
    /// No default: a plain [`delete`](Self::delete) here would take the file.
    fn delete_directory<'a>(
        &'a self,
        path: &'a AppPath,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>>;

    /// Renames/moves a file or directory within this volume.
    ///
    /// Both source and destination paths are relative to the volume root.
    /// When `force` is false, returns `AlreadyExists` if the destination exists.
    /// When `force` is true, proceeds even if the destination exists (POSIX rename
    /// silently overwrites).
    ///
    /// **`force == true` still never takes a folder that holds something**: it
    /// refuses (typically `ENOTEMPTY`), as the local kernel does. The user
    /// confirmed replacing one entry, never a tree, and the verbs a backend
    /// reaches for don't refuse by themselves: WebDAV's `MOVE` with
    /// `Overwrite: T` deletes the whole destination tree, and `mv -f` moves the
    /// source INTO the folder. Enforced by
    /// `conformance::assert_forced_rename_keeps_a_non_empty_dir`.
    ///
    /// **`force == false` is a strict contract**, and it's the only thing standing
    /// between a move and the file it would replace: every caller that hasn't yet
    /// asked the user passes `false` and reads the refusal as "stop, there's
    /// something here". A backend that overwrote anyway turns each of those
    /// prompts into a destroyed file with no error to notice.
    ///
    /// **A shared conformance assertion enforces this**: every backend that
    /// implements `rename` runs
    /// `conformance::assert_rename_refuses_an_existing_destination` (test builds
    /// only).
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        let _ = (from, to, force);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Whether renaming the entry at `path` is one cheap server-side call here,
    /// or a copy of its bytes plus a delete ([`RenameWork`], `server_side.rs`).
    ///
    /// ❗ Every caller of [`rename`](Self::rename) asks this first, and sends a
    /// [`RenameWork::CopyThenDelete`] entry through the transfer engine as a
    /// same-volume move (progress, pause, cancel, journaling) instead of
    /// calling `rename`. ❌ Never inferred from a backend kind: the answer is
    /// per entry (S3 renames a small file in one call, a folder never).
    ///
    /// Default `OneCall`, with no I/O.
    ///
    /// A volume that can answer `CopyThenDelete` says so up front with
    /// [`renames_can_copy`](Self::renames_can_copy).
    fn rename_work<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<RenameWork, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Ok(RenameWork::OneCall) })
    }

    /// Whether [`rename_work`](Self::rename_work) can answer `CopyThenDelete`
    /// for some entry here, asked with no I/O: a move within this volume may be
    /// a server-side copy per object. Published as
    /// `VolumeCapabilities::renames_can_copy`, so the Move dialog scans such a
    /// move instead of skipping the scan as it does for a one-call rename.
    ///
    /// Default `false`, matching `rename_work`'s `OneCall`. S3 answers `true`.
    fn renames_can_copy(&self) -> bool {
        false
    }

    /// Counts the files under `path` (a file counts as one), stopping once
    /// more than `cap` are found ([`SubtreeTally::complete`] is then `false`).
    /// What a rename that copies would move, for the rename editor to decide
    /// whether to confirm first.
    ///
    /// Default: one listing per folder ([`server_side::tally_by_listing`]). An
    /// object store overrides it with a recursive listing, a thousand keys per
    /// request whatever the nesting.
    fn tally_subtree<'a>(
        &'a self,
        path: &'a AppPath,
        cap: u64,
    ) -> Pin<Box<dyn Future<Output = Result<SubtreeTally, VolumeError>> + Send + 'a>> {
        Box::pin(server_side::tally_by_listing(self, path, cap))
    }

    /// Deletes several FILES, answering one result per path, in order.
    ///
    /// The batch form of [`delete`](Self::delete), for a move's source sweep:
    /// an object store deletes a thousand keys per request (`DeleteObjects`).
    /// ❗ Files only, each one a path the caller just listed as a file: a
    /// backend may delete by key without the folder check `delete` makes. A
    /// path already gone answers `Ok`.
    ///
    /// Default: [`delete`](Self::delete) per path.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn delete_files<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<Result<(), VolumeError>>> + Send + 'a>> {
        Box::pin(async move {
            let mut results = Vec::with_capacity(paths.len());
            for path in paths {
                results.push(match self.delete(path).await {
                    Err(VolumeError::NotFound(_)) => Ok(()),
                    other => other,
                });
            }
            results
        })
    }

    /// How many files one [`delete_files`](Self::delete_files) call removes in
    /// a single request, for a backend that batches on the wire; `None` (the
    /// default) when it deletes one file at a time.
    ///
    /// A delete walker hands such a backend its files in chunks of this size,
    /// pausing and checking Cancel between chunks, instead of one
    /// [`delete`](Self::delete) per file: on an object store that's a capped
    /// listing, a stat, and a delete per object, three thousand requests for a
    /// folder of a thousand files where two batches do.
    fn delete_batch_size(&self) -> Option<std::num::NonZeroUsize> {
        None
    }

    /// The rows `dir`'s listing gives `files` now, for a caller that listed them before and must
    /// know they're still the same right before it deletes them. One that's gone has no row, and
    /// rows nobody asked for may come along.
    ///
    /// ❗ The rows of [`list_directory`](Self::list_directory), ❌ never of
    /// [`get_metadata`](Self::get_metadata), whose date is another one on an object store.
    ///
    /// Default: the whole listing. A backend that batches its deletes
    /// ([`delete_batch_size`](Self::delete_batch_size)) overrides it to list only the stretch of
    /// names `files` cover: a big folder is asked about once per batch.
    ///
    /// # Errors
    ///
    /// `NotFound` when the folder is gone, and every file with it.
    fn list_files_again<'a>(
        &'a self,
        dir: &'a AppPath,
        files: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        let _ = files;
        self.list_directory(dir, None)
    }

    // ========================================
    // Mutation notification
    // ========================================

    /// Called after a successful mutation (create, delete, rename, or a
    /// `write_from_stream` that landed) so a pane showing `parent_path` updates
    /// without waiting for a watcher event.
    ///
    /// **Default is a no-op**, because what "update the listing" means belongs to
    /// the host, not to this crate. Every mutable backend overrides it:
    /// `LocalPosixVolume` stats through `std::fs` and patches the app's listing
    /// cache (`cmdr_local::mutation`), while `SmbVolume` and `MtpVolume`
    /// build the entry from their own protocol's `get_metadata`. Their watchers
    /// are lossy under load, so this patch is what keeps a destination pane
    /// honest after a bulk copy. A read-only or test backend leaves the default.
    ///
    /// Fire-and-forget: no error propagation, because a failed cache patch must
    /// never fail the mutation that already succeeded.
    fn notify_mutation<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        parent_path: &'a AppPath,
        mutation: MutationEvent,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        let _ = (volume_id, parent_path, mutation);
        Box::pin(async {})
    }

    // ========================================
    // Lifecycle: Optional, default no-op
    // ========================================

    /// How live this volume's SESSION is, or `None` when it has no session to
    /// speak of (a local disk, an archive, the git portal).
    ///
    /// Every connecting backend answers: SMB, SFTP, WebDAV, and ADB. The frontend
    /// draws the switcher dot from it and the reconnect manager decides whether to
    /// run a backoff cycle.
    ///
    /// ❗ **`is_some()` is not an "is this SMB" test.** Four backends answer, so a
    /// caller that means "SMB" has to ask [`backend_kind`](Self::backend_kind)
    /// instead; the alternative is the SMB indexer receiving an `sftp://` root.
    fn connection_state(&self) -> Option<ConnectionState> {
        None
    }

    /// Which session this volume is on: a counter its backend bumps each time
    /// a reconnect SUCCESSFULLY installs a new session in place, and never
    /// otherwise (❌ not on a reconnect that found the session already live, ❌
    /// not on a state flip). `None` (the default) when the backend keeps no such
    /// counter.
    ///
    /// Read beside [`connection_state`](Self::connection_state): a volume that
    /// reads live on a NEWER generation than the one a failing call started on
    /// was reconnected while that call ran, so the call's transport error was the
    /// old session's and the work is worth running again
    /// (`crates/cmdr-operations/src/transfer/volume_outage.rs`). A `None` keeps
    /// such an error what it was.
    fn connection_generation(&self) -> Option<u64> {
        None
    }

    /// Which backend serves this volume.
    ///
    /// For the few app decisions that are genuinely about the transport (which
    /// indexer transport may walk it, and whether any may at all; whether the file
    /// viewer treats its paths as local; whether an SMB upgrade has anything to do).
    ///
    /// No default: walks and name rules go by it, and a wrong `Local` takes a server's
    /// links for folders ([`BackendKind::listings_mark_links`]).
    /// ❌ The kind itself is never published to the frontend: `volume-capabilities.ts`
    /// classifies a pane off `fsType` and category, and an un-upgraded SMB share
    /// served by `LocalPosixVolume` would answer `Local` here. A capability derived
    /// from it (`can_be_indexed`) is published, because that's a question about the
    /// backend.
    fn backend_kind(&self) -> BackendKind;

    /// How this volume's native API spells names, which picks the escape alphabet a path on
    /// it takes. Defaults to the backend's ([`BackendKind::namer`]); a backend whose volumes
    /// differ answers per volume (an archive: a 7z names in UTF-16, a zip or tar in bytes).
    /// The operation log reads a pre-escape row through it (`VolumeLookup::namer`).
    fn namer(&self) -> crate::app_path::Namer {
        self.backend_kind().namer()
    }

    /// What a "Sign in" affordance on this volume may ask for, **right now**.
    ///
    /// Asked when the affordance renders, which is after this volume reported
    /// [`VolumeConnection::NeedsCredentials`](host::events::VolumeConnection::NeedsCredentials).
    /// ❗ An implementation whose credential is decided per dial has to answer
    /// from its live state, ❌ never from what the first connection used: that
    /// value is a prediction, and by the time anything reads it the session it
    /// described is gone.
    ///
    /// The default is [`SignInShape::Password`], which is what every backend
    /// that asks for one uses, and it is the safe way to be wrong: a needless
    /// password box is recoverable, while a wrong [`SignInShape::Nothing`]
    /// leaves a volume the user can't sign in to at all. Override it where a
    /// backend has rungs a password can't mend (`SftpVolume`).
    fn sign_in_prompt(&self) -> SignInShape {
        SignInShape::Password
    }

    /// This volume's [`Retirement`] flag, when it keeps one.
    ///
    /// The registry retires a volume as it leaves the registry, and this is how
    /// it reaches the flag: it holds a `dyn Volume` and knows nothing about any
    /// backend's concrete type. A backend reads the same flag back through a
    /// [`SelfHandle`], which is how its watcher and its reconnect loop learn they
    /// have nothing left to act on.
    ///
    /// **Default is `None`**, and that's the honest answer for a backend whose
    /// work never outlives one operation: a local filesystem, an in-archive
    /// listing, a test double. Override it the moment you spawn something that
    /// keeps running between calls, or that thing keeps running after the app has
    /// forgotten your volume. `volume/host/DETAILS.md` § "Writing a new backend".
    fn retirement(&self) -> Option<&Retirement> {
        None
    }

    /// The switch that closes this volume's session for good when a person turns Cmdr's
    /// own connection off ([`OffSwitch`]). `None` for a backend no such switch covers,
    /// which is all of them but SMB.
    fn off_switch(&self) -> Option<OffSwitch> {
        None
    }

    /// Called when the volume is about to be unmounted/unregistered.
    ///
    /// Implementations can use this to clean up resources (disconnect network
    /// sessions, cancel background tasks, etc.). Default is a no-op.
    fn on_unmount(&self) {}

    /// Called when a NEWER instance is taking this volume's id in the registry
    /// while this one may still be serving in-flight work.
    ///
    /// This is NOT an unmount: the device is still there, and every caller that
    /// already holds an `Arc` to this instance (a running transfer, an open
    /// viewer stream, an in-flight listing, the indexer) must keep working on
    /// it. So an implementation may only retire the parts that belong to the
    /// *id* (background tasks, outward-facing events) and must leave the parts
    /// that belong to its *holders* (sessions, handles) alone. Those are
    /// released when the last `Arc` drops.
    ///
    /// The default delegates to [`Volume::on_unmount`], which is the safe
    /// choice for a backend with no live session to protect. Override it when
    /// tearing the resources down mid-flight would break a holder.
    fn on_superseded(&self) {
        self.on_unmount();
    }

    /// Asked of an instance the registry let go ([`on_unmount`](Self::on_unmount):
    /// its last mount went away) by a holder still waiting on it, once
    /// `successor` serves the same lane again (the share was mounted back).
    /// Answers whether this instance now serves its holders as a SUPERSEDED one
    /// would ([`on_superseded`](Self::on_superseded)): its id-scoped parts stay
    /// retired, and [`attempt_reconnect`](Self::attempt_reconnect) dials again,
    /// on its own credentials, until the last `Arc` drops.
    ///
    /// Why the holder keeps this instance instead of switching to `successor`:
    /// a running operation holds its `Arc`s for its whole run, so carrying on
    /// means this one serving again; and its own credentials keep the rights the
    /// work started with (the successor may have signed in as someone else).
    ///
    /// The one caller is a transfer's outage wait
    /// (`crates/cmdr-operations/src/transfer/volume_outage.rs`). ❗ Only a backend
    /// whose `on_unmount` stops its reconnect for good overrides it (SMB). Default
    /// `false`: a reconnect that was never stopped needs nothing, and a backend
    /// with none has nothing to re-arm.
    fn rejoin_as_superseded(&self, _successor: &dyn Volume) -> bool {
        false
    }

    /// Tries to rebuild this volume's underlying session in place after a
    /// transient connection loss. Idempotent and expected to be single-flight.
    ///
    /// Default returns `Err(NotSupported)`. Every backend that answers
    /// [`connection_state`](Self::connection_state) overrides it (SMB, SFTP,
    /// WebDAV, S3, and ADB). Three callers dial it: the frontend reconnect
    /// manager (each backoff tick, and "Retry now"), a backend's own background
    /// loop, and a transfer waiting for its volume to come back
    /// (`crates/cmdr-operations/src/transfer/volume_outage.rs`), which is why it must stay
    /// ONE attempt: the caller owns the patience.
    ///
    /// ❗ An auth refusal comes back as `PermissionDenied` (or `NeedsPassword`)
    /// and stops every caller's retrying: dialing again on stale credentials is
    /// how an account gets locked.
    fn attempt_reconnect<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Reconnect using freshly-entered credentials, replacing whatever was cached.
    ///
    /// Invoked by the "Sign in" affordance the frontend shows when an in-place reconnect
    /// gave up on an auth failure (a password changed on the server). The implementation
    /// runs the normal reconnect with them and, ❗ only once that connected, files them the way
    /// `sign_in.remember` asks (`secret_store::keep_signed_in_secret`, #530), so the next
    /// reconnect is silent. Answers `SignedIn`, which says when a checked Remember box was refused
    /// by the store, so the sheet can say so while the connection stays up. Default
    /// `Err(NotSupported)`; SMB, SFTP, WebDAV, and S3 override it.
    fn reconnect_with_credentials<'a>(
        &'a self,
        _sign_in: secret_store::SignIn,
    ) -> Pin<Box<dyn Future<Output = Result<secret_store::SignedIn, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Files the credentials of a sign-in that ALREADY connected this volume, by
    /// the same rule [`reconnect_with_credentials`](Self::reconnect_with_credentials)
    /// files them after its dial, ❌ without dialing.
    ///
    /// The sheet's "Try again" after `remember_refused` (#603): the round proved
    /// the secret, and a second sign-in would find the session live, dial
    /// nothing, and so save nothing. ❗ Only for the secret that round connected
    /// with: the caller keeps that promise. Refuses what the sign-in refuses
    /// (another account, a rung no secret mends). Default `Err(NotSupported)`;
    /// SMB, SFTP, WebDAV, and S3 override it.
    fn remember_sign_in<'a>(
        &'a self,
        _sign_in: secret_store::SignIn,
    ) -> Pin<Box<dyn Future<Output = Result<secret_store::SignedIn, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    // ========================================
    // Watching: Optional, default no-op
    // ========================================

    /// Whether a `notify`-based OS watch can be established on this volume's
    /// paths, which is the one thing this gates: the listing engine's watch
    /// observer arms a watch only when it's true.
    ///
    /// ❌ Says NOTHING about what such a watch would see. A backend whose paths
    /// don't exist on the local filesystem (MTP), or that has no watcher yet
    /// (SMB), answers `false`; a backend answering `true` still has to declare
    /// its coverage in [`listing_watch_coverage`](Self::listing_watch_coverage).
    fn can_watch_listings(&self) -> bool {
        false
    }

    /// Whether this volume's paths can be accessed via `std::fs` operations
    /// (stat, read_dir, metadata, etc.). True for local filesystems and
    /// OS-mounted network shares. False for protocol-only volumes like MTP.
    ///
    /// No default: a wrong `true` skips the last look before a delete.
    fn supports_local_fs_access(&self) -> bool;

    /// Whether OTHER apps can reach this volume's paths as real filesystem
    /// paths — that is, whether a `file://` URL built from a path this volume
    /// hands out is one Finder, a browser, or a mail client can open.
    ///
    /// A different question from
    /// [`supports_local_fs_access`](Self::supports_local_fs_access), which asks
    /// whether CMDR should reach a path through `std::fs`. A direct-SMB volume
    /// answers `false` there (its own I/O goes over smb2) while answering `true`
    /// here, because the share stays OS-mounted alongside the smb2 session and
    /// its paths are ordinary `/Volumes/…` paths. Conflating the two is what
    /// made a drag out of an SMB pane offer file promises only, which every
    /// drop target except Finder rejects.
    ///
    /// Consumed by the macOS drag-out path (`commands::file_system::drag`) and
    /// Quick Look to pick what they can offer. Default: whatever
    /// `supports_local_fs_access` says, which is right for every backend where the
    /// two questions coincide.
    ///
    /// An overriding backend owes an answer that tracks the MOUNT, not just the
    /// backend kind: a direct SMB volume answers `true` while its share is mounted
    /// and `false` once [`note_root_mount_gone`](Self::note_root_mount_gone) says
    /// otherwise, because a `file://` URL under a mount that's gone opens nowhere.
    fn paths_are_os_visible(&self) -> bool {
        self.supports_local_fs_access()
    }

    /// Whether a file here opens in another app through a working copy on this computer, whose saves
    /// go back to it ("edit files on servers in your own apps", #2577). Only for a backend whose
    /// [`paths_are_os_visible`](Self::paths_are_os_visible) is `false`, and whose files are replaced
    /// whole: by a staged write's landing, or by [`publish_whole`](Self::publish_whole) where
    /// it [`publishes_writes_whole`](Self::publishes_writes_whole). Default: no.
    fn opens_by_working_copy(&self) -> bool {
        false
    }

    /// Whether each file here can have an access list of its own, which a new file doesn't get by
    /// itself and [`write_attributes`](Self::write_attributes) can't carry over (an SMB share). An
    /// edited file's save, and a zip edit, then upload through
    /// [`write_giving_access`](Self::write_giving_access). Default: no.
    fn has_access_lists(&self) -> bool {
        false
    }

    /// Whether this volume stores extended attributes: the byte-level store behind
    /// Finder tags, and later FinderInfo and copy-preserving. Default `false`, whose
    /// `*_xattr*` methods answer [`VolumeError::NotSupported`]. Who answers what, and
    /// the servers' quirks: `crates/cmdr-fs/DETAILS.md` § "Extended attributes".
    fn supports_xattrs(&self) -> bool {
        false
    }

    /// Reads xattr `name` from each of `paths`, one result per path in input order,
    /// each independent of the others. `Ok(None)` is a file with no such attribute;
    /// what a missing file answers is `mode`'s call.
    ///
    /// Async and possibly network-bound, so a caller on a wait of its own bounds it
    /// from outside (`cmdr_fs::deadline`), ❌ never by dropping this future.
    fn read_xattr_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        _name: &'a str,
        _mode: XattrReadMode,
    ) -> Pin<Box<dyn Future<Output = Vec<XattrAnswer>> + Send + 'a>> {
        Box::pin(async move { paths.iter().map(|_| Err(VolumeError::NotSupported)).collect() })
    }

    /// The names of the xattrs each of `paths` carries, one answer per path in input order: what
    /// a delete asks before it takes the only copy. An `Err` is a path that couldn't say, ❌
    /// never an empty list. A missing path may answer either way.
    ///
    /// The default is no I/O: none on a volume that stores none, and an `Err` on one that
    /// stores them and doesn't list them.
    fn list_xattrs_many<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<XattrNames>> + Send + 'a>> {
        let stores = self.supports_xattrs();
        Box::pin(async move {
            let answer = || {
                if stores {
                    Err(VolumeError::NotSupported)
                } else {
                    Ok(Vec::new())
                }
            };
            paths.iter().map(|_| answer()).collect()
        })
    }

    /// Creates or replaces xattr `name` on `path`. A missing file is
    /// [`VolumeError::NotFound`], and is ❌ never created.
    fn write_xattr<'a>(
        &'a self,
        _path: &'a AppPath,
        _name: &'a str,
        _value: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Removes xattr `name` from `path`. Removing one that isn't there succeeds; a
    /// missing file is [`VolumeError::NotFound`]. [`VolumeError::NotSupported`] when
    /// the store keeps what it was told to delete, as a QNAP does with Finder tags:
    /// ❗ so clearing tags writes an empty plist instead (`tags.rs`).
    fn remove_xattr<'a>(
        &'a self,
        _path: &'a AppPath,
        _name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// The model at every path, where it never varies (SMB, SFTP, NFS): the next two default to it.
    fn uniform_attribute_model(&self) -> Option<AttributeModel> {
        None
    }

    /// Whether a person can change attributes here at all ("Change attributes": the mode,
    /// macOS's Locked and Hidden, the DOS attributes): a claim about the BACKEND, folded into
    /// [`capabilities`](Self::capabilities) so the UI greys the command. What one path offers
    /// is [`attribute_model_at`](Self::attribute_model_at)'s. Default: whether a uniform model
    /// exists. `crates/cmdr-fs/DETAILS.md` § "Changing attributes".
    fn supports_attribute_changes(&self) -> bool {
        self.uniform_attribute_model().is_some()
    }

    /// What can change on the items at `path`. Per path, because the local root spans
    /// filesystems (an exFAT stick keeps no modes, an smbfs mount is better reached
    /// directly); async because the local answer is a `statfs`, which a stalled mount can
    /// hang: ❌ never call it under a lock. Default: the uniform model, else
    /// [`Unavailable(NotSupportedHere)`](AttributesUnavailable::NotSupportedHere).
    fn attribute_model_at<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = AttributeModelAnswer> + Send + 'a>> {
        let model = self.uniform_attribute_model();
        let unavailable = AttributeModelAnswer::Unavailable(AttributesUnavailable::NotSupportedHere);
        Box::pin(async move { model.map_or(unavailable, AttributeModelAnswer::Available) })
    }

    /// What the item at `path` itself wears, ❌ never following a link (a link answers as
    /// the link, `kind: Symlink`). A missing path is [`VolumeError::NotFound`]. Default
    /// `NotSupported`.
    fn read_attributes<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Lands EXACTLY `target`'s mode, flags, and DOS attributes on the item at `path` (the
    /// classes its model covers; a class it doesn't is a `NotSupported` refusal), and
    /// answers what the item reads afterwards, which can differ from `target` (a kernel
    /// drops setgid on a group the owner isn't in).
    ///
    /// ❗ The contract:
    /// - Never through a link: a link at `path` refuses with [`AttributeRefusal::Link`].
    /// - When `target.identity` and the item's both say which node they are and differ, it
    ///   refuses with [`AttributeRefusal::NotTheScannedItem`].
    /// - A write is several steps (unlock, chmod, relock). A refused step puts back what the
    ///   earlier ones changed; when that's refused too, the error's `resulted` holds what the
    ///   item reads, so the caller journals it. `resulted: None` means untouched.
    /// - It doesn't tell the listings: the caller calls [`notify_mutation`](Self::notify_mutation)
    ///   (`Modified`) after a write that changed anything.
    ///
    /// Held to it by `conformance::attributes` (every implementing backend). Default
    /// `NotSupported`, untouched.
    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, AttributeWriteError>> + Send + 'a>> {
        let _ = (path, target);
        Box::pin(async {
            Err(AttributeWriteError::untouched(AttributeRefusal::Volume(
                VolumeError::NotSupported,
            )))
        })
    }

    /// Gives the file at `path` to `owner`, as far as the server lets this account: often the group
    /// alone, and only one it's in. Answers what the file wears now, which says how far that got; a
    /// refused part is no error. For a file Cmdr made in place of another one, ❌ never for one a
    /// person owns. Default `NotSupported`.
    fn write_owner<'a>(
        &'a self,
        path: &'a AppPath,
        owner: OwnerIds,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        let _ = (path, owner);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Whether the folder at `path` is where this volume crosses onto another drive or
    /// server it reaches THROUGH that folder: an SMB share's DFS link to another share. A
    /// walk that must stay on one drive (Change attributes) counts it as another drive and
    /// never enters it. Not for the local disk's mount points, which the mount table answers
    /// (`cmdr-operations`'s `mount_boundary`). Default `Ok(false)`: a backend with no such
    /// crossing.
    fn leads_to_another_drive<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Ok(false) })
    }

    /// Whether moving one of this volume's paths to the Trash can land it in a
    /// Trash the user restores from.
    ///
    /// Trash goes through the OS on raw paths (`trashItemAtURL` in
    /// `cmdr-operations`'s `delete/trash.rs`), whatever backend serves the pane,
    /// and the OS keeps a Trash only for a LOCAL disk. On a network mount it
    /// refuses every item with `NSFeatureUnsupportedError` (the engine's
    /// `TrashRefusalKind::NoTrashForVolume`), and a path the OS can't see has
    /// nothing to trash at all. Neither DELETES anything: the items stay put.
    ///
    /// Default `false`, the safe answer for every session, device, and view
    /// backend. A backend reached through `std::fs` answers from the mount its
    /// registration probed. No I/O: callers ask it per row.
    fn has_trash(&self) -> bool {
        false
    }

    /// What a live watch on the listing at `path` observes right now. Used by
    /// `cmdr_listing::Listings::authoritative_listing` to decide
    /// whether a cached listing can replace a real read in write-op pre-flight,
    /// which only [`WatchCoverage::EveryWriter`] allows.
    ///
    /// Two facts fold into the answer, and a backend owes both: whether a watch
    /// is live for this path at all, and what a live one can see. Answer
    /// [`None`](WatchCoverage::None) whenever no watch is attached, including
    /// during the gap between a listing being populated and its watcher being
    /// registered.
    ///
    /// `EveryWriter` is a claim about WHICH WRITERS reach us, not about latency:
    /// every backend has a debounce or settling window between a real change and
    /// the cache reflecting it. See the freshness contract on
    /// `Listings::authoritative_listing` for the per-backend windows callers must
    /// tolerate.
    ///
    /// Default `None`: a new backend claims coverage explicitly or gets none.
    fn listing_watch_coverage(&self, _path: &AppPath) -> WatchCoverage {
        WatchCoverage::None
    }

    /// Keeps whatever this backend arms on demand alive while a pane shows the
    /// directory at `path`; the listing engine drops the answer when the
    /// listing closes.
    ///
    /// For a watch that can't cover the whole volume up front: an SMB share's
    /// `CHANGE_NOTIFY` never hears a DFS link's target, so the SMB backend
    /// watches the link here for as long as a listing behind it is open. Report
    /// what it covers through
    /// [`listing_watch_coverage`](Self::listing_watch_coverage), which stays
    /// `None` until the watch is live.
    ///
    /// Called on the listing open path, after the read: cheap and non-blocking,
    /// detach any I/O. Default `None`: nothing to keep.
    fn watch_listing(&self, _path: &AppPath) -> Option<ListingWatch> {
        None
    }

    /// The one spelling a cached pane listing of `path` is keyed under.
    ///
    /// The app's listing cache stores every listing and answers every lookup (a
    /// backend's change report, the fresh-listing oracle) through this, so two
    /// spellings of one directory reach the same pane. Override it when this
    /// backend's paths arrive spelled more than one way: an MTP storage reports
    /// changes at its `mtp://` URL while its rows carry the inner `/DCIM`.
    ///
    /// Default: `path` verbatim, for a backend with one spelling. Must be pure and
    /// cheap: it runs on every listing lookup.
    fn listing_path(&self, path: &AppPath) -> AppPathBuf {
        path.to_owned()
    }

    // ========================================
    // Copy/Export: Optional, default no-op
    // ========================================

    /// Returns whether this volume can stream its bytes via `open_read_stream`
    /// (that is, it can act as a source in a cross-volume copy). Gates the copy
    /// dialog's "copy from this volume" UI.
    fn supports_export(&self) -> bool {
        false
    }

    /// Whether [`share_link`](Self::share_link) can mint a link to a file here:
    /// a URL anyone can open to download it, for a while. Gates "Copy share
    /// link" in the context menu and the command palette.
    ///
    /// Default `false`, matching `share_link`'s `NotSupported`. S3 answers `true`
    /// (a presigned GET, computed offline).
    fn supports_share_links(&self) -> bool {
        false
    }

    /// A link to the FILE at `path` that anyone can open to download it, valid
    /// for `expires_in`. ❗ The link is a credential: [`ShareLink`] keeps it out of
    /// `Debug`, and ❌ nothing may log what it holds.
    ///
    /// A folder answers [`VolumeError::IsADirectory`]: a link names one object.
    /// Default `NotSupported`; a backend that overrides it answers
    /// [`supports_share_links`](Self::supports_share_links) `true`.
    fn share_link<'a>(
        &'a self,
        path: &'a AppPath,
        expires_in: ShareLinkExpiry,
    ) -> Pin<Box<dyn Future<Output = Result<ShareLink, VolumeError>> + Send + 'a>> {
        let _ = (path, expires_in);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Which metadata classes this backend keeps on what a copy writes, and
    /// which its read streams report: [`MetadataCaps`](crate::metadata::MetadataCaps).
    ///
    /// A claim about the BACKEND, answered without touching a path. The copy
    /// engine reads it to know which classes a copy is about to leave behind
    /// (it asks the source only about those, and only when there are any), and
    /// the archive compress planner reads `reports` to know whether a listing's
    /// [`FileEntry::permissions`](crate::entry::FileEntry::permissions) is a real
    /// mode somebody recorded rather than the `0` of a backend with no
    /// permission concept.
    ///
    /// Default [`MetadataCaps::NONE`](crate::metadata::MetadataCaps::NONE): a
    /// backend that keeps or reports a class says so. ❗ Claiming a class it
    /// doesn't honor fails `conformance::metadata`; reporting a mode without real
    /// bits is worse than reporting nothing, since a non-zero mode is a fact
    /// somebody puts on the user's file. Where each backend stands:
    /// `crates/cmdr-operations/src/transfer/volume/DETAILS.md`
    /// § "Copies keep the source's metadata".
    fn metadata_caps(&self) -> crate::metadata::MetadataCaps {
        crate::metadata::MetadataCaps::NONE
    }

    /// Which dates beyond the modification date this volume's listing of the
    /// directory `path` carries: [`SupportedDates`]. The listing engine reads
    /// it to decide whether a sort by Created or Added can order rows here, or
    /// falls back to Modified.
    ///
    /// Per directory, because the local root volume lists folders on other
    /// filesystems (an exFAT stick under `/Volumes` records no added date);
    /// every other backend answers for itself and ignores `path`. Async
    /// because the local answer is a `statfs` of `path`, which a stalled
    /// network mount can hang: ❌ never call it under a lock.
    ///
    /// Default [`SupportedDates::NONE`]: a backend that fills a date claims
    /// it. ❗ Filling a date it doesn't claim fails
    /// `conformance::assert_listing_dates_are_claimed`. Each backend's answer:
    /// `crates/cmdr-fs/DETAILS.md` § "Which dates each volume lists".
    fn supported_dates<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = SupportedDates> + Send + 'a>> {
        let _ = path;
        Box::pin(async { SupportedDates::NONE })
    }

    /// Whether this volume accepts mutations at all: creating files and
    /// directories, renaming, and deleting.
    ///
    /// A claim about the BACKEND, not about one path or one mount. A read-only
    /// mount of a writable backend still answers `true`; that mount's own
    /// read-only flag is separate and layers on top (it reaches the frontend as
    /// `mountIsReadOnly` on the location).
    ///
    /// The predicate keeps the bare name and the published field spells its
    /// subject out ([`VolumeCapabilities::backend_can_write`]): inside a
    /// `Volume` impl the subject can only be the backend, while the published
    /// struct sits next to the location's mount flag, where it can't.
    ///
    /// Default `false`, matching the `NotSupported` default of every mutation
    /// method above: a backend that implements them opts in, and one that
    /// doesn't can't accidentally advertise writes it will refuse.
    ///
    /// **A shared conformance assertion enforces this**, in whichever direction
    /// the answer claims: every backend's suite runs
    /// `conformance::assert_writability_matches_the_mutations_offered` (test
    /// builds only), so an out-of-date `true` fails rather than reaching the UI
    /// as an enabled button that can't work.
    fn is_writable(&self) -> bool {
        false
    }

    /// The mount this volume sits on, for a backend reached through `std::fs`;
    /// `None` for one that isn't (a session, a device, a view inside a drive).
    /// Folded into `can_be_indexed` below: a local volume on an NFS or FUSE mount
    /// has no index transport, though its backend in general does.
    fn mount_class(&self) -> Option<MountClass> {
        None
    }

    /// This volume's capability surface as DATA, for consumers outside the
    /// backend (it travels over IPC to the frontend).
    ///
    /// ❌ Never override this, and ❌ never compute an answer inside it. It's a
    /// pure fold of the predicates above, and that's the whole point: a
    /// capability has one answer, so growing the surface means adding a
    /// predicate and folding it here. An override would reintroduce exactly the
    /// second source of truth this retired. See
    /// `crates/cmdr-fs/src/volume/capabilities.rs` for what belongs in the
    /// published struct and what stays a backend-side predicate.
    fn capabilities(&self) -> VolumeCapabilities {
        VolumeCapabilities {
            backend_can_write: self.is_writable(),
            can_export: self.supports_export(),
            can_share_links: self.supports_share_links(),
            can_be_indexed: self.backend_kind().can_be_indexed()
                && self.mount_class().is_none_or(MountClass::can_be_indexed),
            renames_can_copy: self.renames_can_copy(),
            has_os_mount_fallback: self.backend_kind().has_os_mount_fallback(),
            can_store_xattrs: self.supports_xattrs(),
            can_change_attributes: self.supports_attribute_changes(),
            opens_by_working_copy: self.opens_by_working_copy(),
        }
    }

    /// How many streaming copy operations can be driven concurrently on this
    /// volume.
    ///
    /// Volumes serialized by a single underlying transport (MTP over USB,
    /// single SMB session without pipelining) return `1`; volumes that support
    /// parallel I/O (local disk, SMB with Phase 3 concurrent `execute`, S3)
    /// return higher. The copy engine takes `min(src, dst, 32)` to decide how
    /// many `FuturesUnordered` tasks to keep in flight. Default `1` preserves
    /// current sequential behavior for any new backend that doesn't override.
    fn max_concurrent_ops(&self) -> usize {
        1
    }

    /// Whether ONE operation on this volume is a local syscall — microseconds,
    /// no transport round trip — rather than a request over a network or a bus.
    ///
    /// This is a claim about COST, which makes it a different question from
    /// [`supports_local_fs_access`](Self::supports_local_fs_access): an
    /// OS-mounted SMB share answers `true` there (its paths do go through
    /// `std::fs`) and would answer `false` here.
    ///
    /// The transfer driver reads it to size its concurrency window
    /// (`crates/cmdr-operations/src/transfer/volume/copy.rs::transfer_concurrency`). A
    /// local volume's [`max_concurrent_ops`](Self::max_concurrent_ops) is a
    /// CPU-core heuristic that has nothing to say about how many requests a
    /// network peer should carry, so it isn't allowed to bound one; a remote
    /// volume's cap is a real transport limit and always is.
    ///
    /// Default `false`, which is the conservative answer in both directions: an
    /// undeclared backend keeps bounding its peer, and keeps every per-file
    /// destination probe the driver would otherwise run.
    fn operations_are_local(&self) -> bool {
        false
    }

    /// Whether extracting from this volume is inherently SEQUENTIAL: the stream
    /// (or a solid block) must be decoded front-to-back, so there's no cheap
    /// random access to an arbitrary entry. `true` for a compressed tar
    /// (`.tar.gz`/`.xz`/`.bz2`/`.zst`) and 7z; `false` for a plain `.tar`, a zip,
    /// and every real filesystem.
    ///
    /// The access-class declaration for the copy planner's one-pass strategy: a
    /// per-entry random read of a sequential archive re-decodes the prefix in
    /// front of each entry, so extracting a whole subtree entry-by-entry is
    /// O(n²). A planner that sees `true` should extract the subtree in ONE
    /// sequential pass. Default `false` keeps the existing per-entry behavior for
    /// random-access backends.
    fn extraction_is_sequential(&self, _path: &AppPath) -> bool {
        false
    }

    /// How many files a copy of `path` (the file itself, or every file under a
    /// folder) can't know the length of until a read reaches its end: a single
    /// `.gz`, whose format records no trustworthy decoded size. Their read
    /// streams declare [`StreamLength::Unknown`] and answer
    /// [`VolumeReadStream::stored_progress`].
    ///
    /// The copy reads it after its scan: such a file is unknown in every size
    /// it reports (a conflict's source size, "overwrite smaller"), ❌ never a
    /// `0`, and its progress says it's an estimate while any is left.
    ///
    /// Answered from what the volume already holds (an archive's parsed
    /// index), ❌ never a walk or a round trip of its own. Default `0`: every
    /// file the backend lists has an exact size.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn unknown_length_files<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = usize> + Send + 'a>>;

    /// How many files this volume holds that its listings leave out, so nobody sees them and no
    /// copy brings them along: an archive's, whose names could lead out of the folder a copy lands
    /// in, or whose place in the tree another entry takes. The pane and a copy's completion say so.
    ///
    /// For the whole volume, ❌ never per folder: a refused name says nothing true about where it
    /// belongs. No I/O: it's what the volume's last listing, scan, or read already knew, so ask
    /// after one of those.
    fn unlisted_files(&self) -> usize;

    /// Opens a ONE-PASS extractor over every file at or under `paths` (any mix of
    /// files and folders), for a SEQUENTIAL source (see
    /// [`extraction_is_sequential`](Self::extraction_is_sequential)). Decoding the
    /// stream once, it yields those files in archive order so the copy engine can
    /// materialize them without the O(n²) per-entry prefix re-decode: a folder's
    /// subtree, the files a folder copy's plan kept, or several selected files.
    ///
    /// Every member it yields has an exact length; a file whose length shows only
    /// at its end refuses the whole extract, ❌ never skipped (read it alone).
    ///
    /// Default `NotSupported`: only a sequential backend (the archive volume)
    /// implements it, and the copy planner calls it only after
    /// `extraction_is_sequential` returns `true`.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_sequential_extract<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn SequentialExtract>, VolumeError>> + Send + 'a>> {
        let _ = paths;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// `paths` (files) in the order a one-pass extract over them
    /// ([`open_sequential_extract`](Self::open_sequential_extract)) yields them,
    /// so a caller that asks for them one by one never asks for a file the
    /// decode already went by. A path the volume can't place keeps its place
    /// relative to the other unplaced ones, after every placed one.
    ///
    /// Answered from what the volume already holds (an archive's parsed index),
    /// ❌ never a read of its own. Default: `paths` as given.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn sequential_extract_order<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Vec<AppPathBuf>> + Send + 'a>> {
        Box::pin(async move { paths.to_vec() })
    }

    /// Scans a path recursively to get statistics for a copy operation.
    /// Returns file count, directory count, and total bytes.
    ///
    /// ⚠️ **No stop and no progress**: this method takes neither, so a walk behind
    /// it runs to completion whatever the user presses. That is fine for its
    /// callers — a single cheap subtree, a test, a per-path step of the default
    /// batch below — and it is why the batch method is the one every transfer
    /// goes through. ❌ Don't reach for this from an operation's pre-flight.
    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<CopyScanResult, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Scans multiple paths to get aggregate + per-path copy statistics, with
    /// nothing to report to and nobody to answer to.
    ///
    /// Convenience over [`scan_for_copy_batch_with_boundary`](Self::scan_for_copy_batch_with_boundary)
    /// for a caller with no dialog and no Cancel button (a test, an internal
    /// probe). ❌ Never override this one; override the boundary-taking method,
    /// which is where every backend's real batch strategy lives.
    fn scan_for_copy_batch<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let boundary = ScanBoundary::silent();
            self.scan_for_copy_batch_with_boundary(paths, &boundary).await
        })
    }

    /// The batch copy scan every transfer runs: aggregate + per-path statistics,
    /// reporting its progress and honoring the user's Cancel and Pause through
    /// one [`ScanBoundary`].
    ///
    /// The returned `BatchScanResult` carries both the rolled-up `aggregate`
    /// (what the scan-preview / pre-flight checks want) and a `per_path` vec
    /// (what the copy engine uses to seed its per-source hints, so it doesn't
    /// have to re-probe each source's type and size with a separate stat).
    ///
    /// **What an implementation owes the boundary.** Call `boundary.file(path, size)`
    /// for every leaf and `boundary.dir(path)` before every directory listing, and
    /// propagate what they return with `?`. That single habit buys four things
    /// at once: a transfer's live tree gets every entry (paths in the CALLER's
    /// form, `ScanRecorder`), the dialog's counters climb instead of showing a frozen
    /// `0 files` for a slow enumeration (the MTP listing of `/DCIM/Camera` with
    /// 1k+ entries is ~17 s of USB round trips), the scan watchdog can tell a
    /// slow share from a dead one, and Cancel and Pause reach a walk that would
    /// otherwise run for minutes with no way to stop it.
    ///
    /// ❗ **Ask `boundary.leaves_out(name, is_directory)` of every LISTED child
    /// first**, and skip one it answers `true` for: neither counted, recorded, nor
    /// walked. That's how a transfer that skips OS junk files (`.DS_Store`, `Thumbs.db`,
    /// `crate::os_junk_files`) gets totals that match what it writes. A selected
    /// top-level path is never asked. The per-path default below can't honor it
    /// (it sees only totals), so a backend with directories overrides this.
    ///
    /// ❗ **Ask BEFORE the round trip, not after.** A boundary on the far side of
    /// a listing is a boundary the user waits out; over a sleeping NAS that is
    /// seconds per directory.
    ///
    /// ❗ **A stopped scan returns [`VolumeError::Cancelled`], ❌ never a partial
    /// result.** Callers read the totals as the size of the transfer they are
    /// about to run, so a truncated total that looks successful is a progress bar
    /// that finishes at 30% and a space check that passes when it shouldn't.
    /// `ScanBoundary::file` / `dir` already hand back exactly that error.
    ///
    /// The default iterates over `scan_for_copy` per path, asking the boundary
    /// between paths. That is honest for a backend whose per-path scan is cheap
    /// and bounded (in-memory, an archive's central directory) and ❌ not enough
    /// for one that walks a real tree per path: a backend with expensive per-path
    /// I/O overrides this to batch (SMB pipelines its stats over one session; MTP
    /// groups paths by parent and lists each parent once) and gets a boundary
    /// inside its own recursion at the same time.
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<BatchScanResult, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mut aggregate = CopyScanResult {
                file_count: 0,
                dir_count: 0,
                total_bytes: 0,
                dedup_bytes: 0,
                // Aggregate over multiple paths: meaningless for a batch.
                // Callers that need per-path type should read `per_path`.
                top_level_is_directory: false,
                top_level_modified_at: None,
                top_level_created_at: None,
            };
            let mut per_path = Vec::with_capacity(paths.len());
            for path in paths {
                boundary.check().await?;
                let scan = self.scan_for_copy(path).await?;
                aggregate.file_count += scan.file_count;
                aggregate.dir_count += scan.dir_count;
                aggregate.total_bytes = aggregate.total_bytes.saturating_add(scan.total_bytes);
                aggregate.dedup_bytes = aggregate.dedup_bytes.saturating_add(scan.dedup_bytes);
                boundary.subtree(path, &scan).await?;
                per_path.push((path.clone(), scan));
            }
            Ok(BatchScanResult {
                aggregate,
                per_path,
                files: None,
            })
        })
    }

    /// Checks destination for conflicts with source items.
    /// Returns list of files that already exist at destination.
    ///
    /// ❗ **A destination that isn't there yet holds nothing, so the answer is an
    /// empty list, never [`VolumeError::NotFound`].** Pasting into a folder the
    /// transfer is about to create is an ordinary thing to do, and this
    /// pre-flight runs before anything is created. The caller propagates what
    /// comes back, so reporting the missing directory doesn't produce an odd
    /// conflict list; it refuses a legitimate copy outright, over a destination
    /// that is empty in the only sense that matters.
    ///
    /// [`scan_walk::scan_conflicts`]
    /// keeps that for a backend with nothing special to say about the listing; a
    /// backend that lists its own way owes it by hand. Pinned by
    /// [`conformance::assert_conflict_scan_reads_a_missing_destination_as_empty`].
    fn scan_for_conflicts<'a>(
        &'a self,
        source_items: &'a [SourceItemInfo],
        dest_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ScanConflict>, VolumeError>> + Send + 'a>> {
        let _ = (source_items, dest_path);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Gets space information for this volume.
    fn get_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Space for a readout that polls it every few seconds (the space poller).
    /// Defaults to [`get_space_info`](Self::get_space_info).
    ///
    /// A backend whose exact figure is expensive may answer from a recent exact
    /// reading plus what a cheap one says moved since: on macOS the local backend
    /// pays `statfs` here, where `get_space_info` asks CacheDelete for purgeable
    /// space at ~6.5 ms of CPU. Anything that acts on the figure once (the transfer
    /// pre-flight) keeps calling `get_space_info` / `get_space_info_at`.
    fn get_live_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        self.get_space_info()
    }

    /// Space for the filesystem that holds `path`. Defaults to
    /// [`get_space_info`](Self::get_space_info), the volume's one figure.
    ///
    /// A volume spanning several filesystems answers per path: a phone over ADB
    /// mounts a read-only system image at `/` (no room ever) beside its shared
    /// storage and any SD card. The transfer pre-flight asks this about the
    /// destination folder, so a copy is judged against the filesystem it lands
    /// on. The pane's indicator and the space poller keep the volume's figure.
    fn get_space_info_at<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
        let _ = path;
        self.get_space_info()
    }

    /// Whether a write into `path` would be taken right now, and if not, why, as
    /// far as this backend can tell WITHOUT writing anything.
    ///
    /// `path` is a destination folder that may not exist yet (a copy creates it),
    /// so a backend answers for the nearest existing folder at or above it.
    /// Default [`WriteAccess::Unknown`]: a backend with no way to ask says so, and
    /// ❌ never answers a guess. The transfer pre-flight asks this BEFORE it
    /// measures space, so a folder nothing can be written to never reads as a full
    /// one.
    fn write_access_at<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = WriteAccess> + Send + 'a>> {
        let _ = path;
        Box::pin(async { WriteAccess::Unknown })
    }

    /// Recommended poll interval for live disk-space monitoring.
    ///
    /// Local volumes use a short interval (2 s) because their live reading
    /// ([`get_live_space_info`](Self::get_live_space_info)) is mostly a
    /// microsecond `statfs`. Network and MTP volumes use a longer interval (5 s)
    /// to avoid unnecessary traffic. Returns `None` if space polling is not
    /// meaningful for this volume type (for example, in-memory test volumes).
    fn space_poll_interval(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(2))
    }

    // ========================================
    // Capability hints for copy optimization
    // ========================================

    /// Returns the local filesystem path if this volume is backed by one.
    /// Used to optimize local-to-local copies using native OS APIs (such as copyfile on macOS).
    /// Returns None for non-local volumes (MTP, S3, FTP, etc.).
    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }

    /// The home folder, for a volume that stands in for the computer's own disk
    /// without being backed by it (the browser demo's one volume): a path label
    /// then reads as the desktop words its own disk's, `~/Documents` and
    /// `/Applications` rather than `<volume name>/…`. `None` for every real
    /// backend; the local disk is recognized by its `local_path` instead.
    fn stands_in_for_own_disk(&self) -> Option<&AppPath> {
        None
    }

    /// The one local FILE this volume presents as a folder: an archive whose
    /// `.zip` (or tar, 7z) sits on a local filesystem. `None` for every other
    /// backend, and for an archive on a remote parent (direct SMB, MTP) or inside
    /// another archive, where no `std::fs` call reaches it.
    ///
    /// The copy engine reads that file's own `com.apple.quarantine` here, once per
    /// extract, to hand it to every item the extract creates (Gatekeeper's rule).
    /// It's a question about the volume's backing, so the engine asks it without
    /// knowing which backend it holds, and the backend never reads its own
    /// parent's metadata.
    fn local_backing_file(&self) -> Option<&AppPath> {
        None
    }

    /// Returns true if this volume supports streaming read/write operations.
    fn supports_streaming(&self) -> bool {
        false
    }

    /// Whether this backend can consume a stream whose final length is unknown.
    ///
    /// Separate from [`supports_streaming`](Self::supports_streaming): a protocol may
    /// stream files yet need each length first. ❗ Can turn `false` on a live volume
    /// whose server shows it by refusing a write (`VolumeError::LengthRequired`).
    fn supports_unknown_length_writes(&self) -> bool {
        false
    }

    /// Whether `rename(from, to, force = true)` replaces an existing file at
    /// `to` atomically, without first removing or moving it in a separate step.
    ///
    /// Callers publishing validated generated output use this to choose between
    /// one atomic replacement and a tracked aside/restore sequence. The default
    /// is conservative because many protocols implement force by deleting first.
    fn supports_atomic_replace_rename(&self) -> bool {
        false
    }

    /// Whether `create_directory` reliably returns `VolumeError::AlreadyExists`
    /// when a directory of the same name already exists at the path.
    ///
    /// The scan-as-you-merge folder-merge walker
    /// (`crates/cmdr-operations/src/transfer/volume/strategy.rs`) uses the `AlreadyExists`
    /// result as the signal that a destination level PRE-EXISTED and must be
    /// merged into (list it once, resolve clashing children) rather than created
    /// fresh. No default: a wrong `true` skips the look at what's there. `true` is LocalPosix (`std::fs::create_dir` →
    /// `ErrorKind::AlreadyExists`), SMB (smb2 typed STATUS_OBJECT_NAME_COLLISION),
    /// and InMemory. `MtpVolume` overrides to `false`: the MTP protocol allows
    /// same-name sibling objects and `create_folder` silently makes a duplicate
    /// `photos` instead of erroring, so the walker must pre-check existence on
    /// MTP before creating — a blindly-created duplicate would make the merge
    /// target the wrong directory.
    fn create_directory_errors_on_existing_dir(&self) -> bool;

    /// Whether a NEW name Cmdr creates here goes out composed (NFC), whatever
    /// spelling the name arrived in. Read through
    /// [`spell_new_name`](Self::spell_new_name), ❌ never directly.
    ///
    /// For a backend that stores a name's bytes as sent while the clients sharing
    /// it expect one spelling. SMB, SFTP, and WebDAV answer `true`: macOS hands
    /// out many local names decomposed, and a decomposed name on a share is one
    /// Finder (over the kernel mount, which composes on lookup), Windows, and
    /// Linux clients list and then can't open, while on an SFTP or WebDAV server
    /// it's one that web servers and scripts matching bytes don't find. Default
    /// `false`: the name goes out as given.
    ///
    /// ❗ A new name only: a copy or move to a free name, a new folder or file, a
    /// rename's target, a ` (1)` rename pick. An operation that addresses an
    /// EXISTING entry (an overwrite, a merge into a folder that's there, a move
    /// that keeps an entry's name) uses that entry's stored bytes, or it plants a
    /// look-alike beside it.
    fn composes_new_names(&self) -> bool {
        false
    }

    /// Whether this volume's own lookups find a name whatever Unicode form it's
    /// asked in, so one folder can't be made to hold two spellings of it here.
    ///
    /// A write guard reads it to skip the listing it would otherwise take to find
    /// a look-alike after a lookup missed (`crates/cmdr-operations/src/look_alike.rs`): here
    /// the miss already means there's none. `LocalPosixVolume` answers `true` on
    /// macOS (APFS and HFS+ match names normalization-insensitively), though a
    /// share it mounted can hold both, written by another machine: the starts
    /// refuse those (`crates/cmdr-operations/src/twin_names.rs`). Default
    /// `false`, the byte-exact answer (SMB, SFTP, MTP, ADB, an in-memory store),
    /// which costs a listing only for a non-ASCII name nothing matched.
    fn matches_names_in_any_unicode_form(&self) -> bool {
        false
    }

    /// What two names that differ only in Unicode form are in the directory `path`, which the
    /// listing engine asks with every read: [`UnicodeForms`]. Per directory and async, and ❌ never
    /// under a lock, for the reasons [`supported_dates`](Self::supported_dates) gives. Default
    /// [`UnicodeForms::CantTell`], which is always safe.
    fn unicode_forms<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = UnicodeForms> + Send + 'a>> {
        let _ = path;
        Box::pin(async { UnicodeForms::CantTell })
    }

    /// `name` as this volume wants a NEW entry spelled: composed where
    /// [`composes_new_names`](Self::composes_new_names) asks for it, else as given.
    /// ❌ Don't override; answer `composes_new_names` instead.
    fn spell_new_name<'n>(&self, name: &'n str) -> std::borrow::Cow<'n, str> {
        if self.composes_new_names() {
            crate::name_fold::composed(name)
        } else {
            std::borrow::Cow::Borrowed(name)
        }
    }

    /// Opens a streaming reader for the given path.
    ///
    /// Returns a VolumeReadStream that yields chunks of data.
    /// The stream must be fully consumed or dropped before other operations.
    ///
    /// # Streaming requirement
    ///
    /// **Must stream.** Don't read the whole file into a `Vec<u8>` inside
    /// this method and hand chunks of it back. That's just pre-buffering
    /// with extra steps. A user streaming an 8 GB file would allocate 8 GB
    /// of RAM before the consumer sees a single byte. Drive the backend on
    /// demand from `next_chunk` (smb2: an `smb2::FileDownload`; MTP: bounded
    /// `GetPartialObject64` windows). If the backend gives you a borrowed
    /// handle, use a bounded producer/consumer channel (see `SmbReadStream`
    /// for the pattern).
    ///
    /// Peak memory per transfer should be bounded by a small chunk buffer
    /// (~1 MiB) regardless of file size.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Opens a streaming reader with an optional size hint from the caller.
    ///
    /// Network-backed volumes can use the hint to pick a faster compound
    /// request path for small files (e.g., SMB's CREATE+READ+CLOSE compound)
    /// instead of the 3-RTT streaming open. Backends that can't use the hint
    /// fall through to `open_read_stream`.
    ///
    /// The hint is best-effort. Callers pass `None` when they don't know
    /// the size ahead of time, and the backend must work correctly either
    /// way.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream_with_hint<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let _ = size_hint;
        self.open_read_stream(path)
    }

    /// [`open_read_stream_with_hint`](Self::open_read_stream_with_hint) for a
    /// copy, told what the copy will ask the stream's `metadata` and
    /// `metadata_outline` about (`ask`), so a backend that learns a class in a
    /// frame its open already sends asks for it only when someone will look:
    /// `SmbVolume` lists a file's named streams in the read's own frame, and
    /// reads their values only for a destination that keeps xattrs.
    ///
    /// The stream still answers `metadata(wanted)` for any `wanted`; a class
    /// `ask` left out may just come back empty. Default: the hinted open, which
    /// is right for every backend whose open learns the same either way. ❗ A
    /// wrapper volume forwards it.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
        ask: crate::metadata::MetadataAsk,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let _ = ask;
        self.open_read_stream_with_hint(path, size_hint)
    }

    /// Opens a read stream for BACKGROUND bulk work (media enrichment prefetch),
    /// bracketed by [`begin_scan_session`](Self::begin_scan_session) /
    /// [`end_scan_session`](Self::end_scan_session).
    ///
    /// A backend may route it over scan-scoped resources so concurrent background
    /// reads don't serialize on — or compete with — the session the pane browses
    /// through: `SmbVolume` serves small hinted files from its scan-connection
    /// pool via the 1-RTT compound read (see `crates/cmdr-smb/src/volume/scan_pool.rs`). Semantically
    /// identical to [`open_read_stream_with_hint`](Self::open_read_stream_with_hint),
    /// which is also the default.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream_for_scan<'a>(
        &'a self,
        path: &'a AppPath,
        size_hint: Option<u64>,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.open_read_stream_with_hint(path, size_hint)
    }

    /// Opens a streaming reader that starts at a byte offset (resumable read).
    ///
    /// Streams `[offset, size)` of `path`. `offset == 0` is equivalent to
    /// [`open_read_stream`](Self::open_read_stream) (the whole file). The
    /// returned stream's `total_size()` reports the FULL file size (not the
    /// remaining tail), so a resumed transfer's progress stays anchored to the
    /// whole file; `bytes_read()` counts only this segment.
    ///
    /// A version-blind primitive: nothing checks the file is the one an earlier
    /// read saw, so a copy carried on after an outage goes through
    /// [`resume_read_stream`](Self::resume_read_stream) instead, which several
    /// backends build on this. A non-zero `offset` streams exactly
    /// `[offset, size)` with no gap or overlap.
    ///
    /// Default is `NotSupported`. MTP, ADB, S3, WebDAV, NFS, and the archive
    /// route implement it; `MtpVolume`'s and `AdbVolume`'s `open_read_stream`
    /// route through it with `offset == 0`.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_read_stream_at_offset<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        let _ = (path, offset);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Opens `path` again from byte `offset`, once this backend has proven the
    /// file is still `version` (what [`VolumeReadStream::source_version`] said
    /// when the first stream opened it). How a copy carries on after an outage
    /// longer than its backend bridges by itself, keeping the bytes it already
    /// wrote rather than running the file again from its first byte.
    ///
    /// Contract, every part load-bearing:
    ///
    /// - **Proof before bytes.** A file that isn't `version` any more answers
    ///   [`VolumeError::SourceChanged`] carrying `path`, before any byte is
    ///   read: bytes of the new version spliced onto the old one's are a
    ///   corrupt copy. A file that's gone answers `NotFound`.
    /// - **Exactly `[offset, size)`**, no gap and no overlap. `total_size()`
    ///   reports the FULL file size, like
    ///   [`open_read_stream_at_offset`](Self::open_read_stream_at_offset).
    /// - **The same `version` carries on**: the stream's own `source_version`
    ///   answers the first open's, so a file that changed while the first
    ///   stream still read is caught at whichever resume comes next.
    /// - **The metadata is the first stream's.** The engine answers it for the
    ///   resumed stream, so a backend needn't ask again.
    ///
    /// Default: for a [`comparable`](SourceVersion::comparable) version, the
    /// offset open ([`open_read_stream_at_offset`](Self::open_read_stream_at_offset)),
    /// kept only when the version the new stream names is the same by that
    /// version's own rule, and `SourceChanged` otherwise, dropped before a
    /// byte is read. So a backend whose offset open learns the version anyway
    /// (S3, WebDAV, NFS, SFTP) needs no override. Any other version, or a
    /// backend with no offset open, is `NotSupported`, and the caller runs the
    /// file again from its first byte. Where each backend stands:
    /// `crates/cmdr-operations/src/transfer/DETAILS.md` § "Carrying a file on
    /// after a long outage".
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn resume_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
        version: &'a SourceVersion,
        offset: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if version.is_same_as(version).is_none() {
                return Err(VolumeError::NotSupported);
            }
            let stream = self.open_read_stream_at_offset(path, offset).await?;
            match stream.source_version() {
                Some(now) if version.is_same_as(&now) == Some(true) => Ok(stream),
                _ => Err(VolumeError::SourceChanged(path.wire().into_owned())),
            }
        })
    }

    /// Whether a file on this volume has to be copied to the local disk before
    /// something can read it by position: its entries come out as streams only,
    /// and replaying a stream from the start for every seek would cost a
    /// decode per read. An archive answers `true`, so an archive inside it
    /// unpacks to a local copy (`VolumeHost::scratch`) before it parses.
    ///
    /// Default `false`: a backend that has no positioned reads either leaves
    /// [`read_range`](Self::read_range) unanswered, and an archive on it reads
    /// as unreadable rather than costing a full copy per browse.
    fn reads_need_a_local_copy(&self) -> bool {
        false
    }

    /// Reads a bounded byte range `[offset, offset + len)` of `path`, returning
    /// the bytes actually read.
    ///
    /// The positioned, `pread`-shaped primitive that backs **remote-archive
    /// browsing**: the archive byte source calls this to feed `rc-zip`'s sans-IO
    /// reader a few ranges (the tail for the central directory, then each entry's
    /// compressed span) without downloading the whole `.zip`. Unlike
    /// [`open_read_stream_at_offset`](Self::open_read_stream_at_offset) — a
    /// stream-to-EOF — this returns exactly the requested window.
    ///
    /// Returns fewer than `len` bytes ONLY at end of file (a read wholly past the
    /// end yields an empty `Vec`); the backend fills the window from as few
    /// backend round-trips as it can, so a caller never has to loop for a network
    /// short read. `len` is caller-bounded (the archive source uses ≤ a tail-sized
    /// window), so buffering the range is safe — this is NOT a whole-file read.
    ///
    /// Default is `NotSupported`. Implemented by the backends that can back a
    /// remote archive: `LocalPosixVolume` (`pread`), `SmbVolume` (a positioned
    /// SMB READ), and `MtpVolume` (a `GetPartialObject64` window). A backend that
    /// can't do positioned reads leaves the default, and the archive layer treats
    /// its archives as unreadable rather than misbehaving.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn read_range<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + 'a>> {
        let _ = (path, offset, len);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Opens `path` once for many positioned reads ([`VolumeRandomReader`]).
    ///
    /// [`read_range`](Self::read_range)'s sibling for a caller that reads one file
    /// over and over: the file viewer holds one for a whole session over a file
    /// whose bytes it would otherwise pull through an OS mount or a temp copy.
    ///
    /// Default is `NotSupported`, and the caller falls back to what it did before.
    /// Implemented by `SmbVolume` (one smb2 `FileReader`). A local volume leaves
    /// the default: its paths open with `std::fs`, which is already a held handle.
    #[allow(
        clippy::type_complexity,
        reason = "async trait method returns a pinned boxed future by design"
    )]
    fn open_random_reader<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeRandomReader>, VolumeError>> + Send + 'a>> {
        let _ = path;
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Whether pausing a streaming read from this volume needs to release a
    /// scarce backend resource (rather than park the open stream in place).
    ///
    /// `false` for every backend now — including MTP, whose reads are bounded
    /// windows that hold the one-per-device PTP session only DURING a window, not
    /// between them, so a pause has nothing to release and just stops starting the
    /// next window. The predicate is kept as the trait extension point for a
    /// hypothetical future backend whose stream genuinely pins a resource across
    /// the whole read; the copy wrapper no longer reads it. `MtpVolume` restates
    /// the same `false` explicitly, because "the PTP session is held only DURING
    /// a window" is the non-obvious half of that answer and belongs next to the
    /// windowing code.
    fn pause_releases_read_stream(&self) -> bool {
        false
    }

    /// Keeps what reading this volume needs warm for as long as the answer
    /// lives: a transfer reading from this volume takes one when it starts
    /// running and drops it when it settles, so a pause between files can't
    /// let the volume give up what the next file needs (a restic repo's
    /// index, which otherwise goes after five idle minutes or for another
    /// repo's). Taking and dropping it does no I/O. `None` (the default):
    /// nothing to keep.
    fn hold_for_transfer(&self) -> Option<TransferHold> {
        None
    }

    /// Keeps this volume the place it is for as long as the answer lives: a reconnect that
    /// can't prove it leads to the same place stays out, and is tried again. A write operation
    /// takes one on every volume it names when it's registered, and drops it when it settles,
    /// because it carries on by itself after an outage, and a move deletes originals.
    ///
    /// `None` (the default): this volume doesn't tell, so its reconnects aren't held to it.
    fn hold_same_place(&self) -> Option<TransferHold> {
        None
    }

    /// Whether this volume leads to the place `was` was, for somebody who comes back to it after a
    /// time nobody held it ([`hold_same_place`](Self::hold_same_place)): an edited file's next save
    /// can come days later. Without `was`, what to know the place by next time.
    ///
    /// [`PlaceNow::NotTold`](host::same_place::PlaceNow::NotTold) (the default): this volume doesn't tell.
    /// An error is a connection that went, ❌ never a place that can't be proven, which is
    /// [`PlaceNow::Another`](host::same_place::PlaceNow::Another).
    fn place_now<'a>(
        &'a self,
        was: Option<&'a host::same_place::PlaceLook>,
    ) -> Pin<Box<dyn Future<Output = Result<host::same_place::PlaceNow, VolumeError>> + Send + 'a>> {
        let _ = was;
        Box::pin(async { Ok(host::same_place::PlaceNow::NotTold) })
    }

    /// Whether a running transfer reading from this volume should AUTO-YIELD to
    /// foreground device work mid-copy (don't start the next read window while
    /// foreground work is pending; resume from the current offset once it drains),
    /// without the user pausing.
    ///
    /// `true` only for MTP. Its reads are bounded windows on every phone, so a
    /// foreground listing/nav already slips in between windows (its
    /// `foreground_pending` answers `false` during a held-open read, which can't
    /// let anyone in); this opt-in additionally
    /// keeps the copy from immediately re-grabbing the device lock and starving
    /// foreground — the copy's per-window checkpoint behaves like the index scan's
    /// `background_yield_point`, parking until foreground drains. No session is
    /// released; "yield" means "don't start the next window."
    ///
    /// `false` (default): the auto-yield arm in `CheckpointStream` is a no-op, so
    /// local FS, SMB, and in-memory transfers behave exactly as before.
    fn supports_foreground_yield(&self) -> bool {
        false
    }

    /// Whether a running transfer WRITING to this volume should stand aside for
    /// foreground work on it, in SHORT, HARD-CAPPED slices, between write chunks.
    ///
    /// Separate from [`supports_foreground_yield`](Self::supports_foreground_yield)
    /// (the SOURCE/read opt-in) ON PURPOSE, and must NOT be collapsed into it. A
    /// write holds an OPEN handle across the pause, so the destination yield MUST
    /// be bounded (a hard cap in `CheckpointStream`), never the unbounded park the
    /// read side uses. Only SMB opts in: its writes are discrete SMB2 WRITE chunks
    /// with NO oplock or lease requested (`crates/cmdr-smb/src/volume/write_stream.rs`), so a brief, capped
    /// park between chunks is safe. ❌ MTP must NEVER opt in: an MTP upload streams
    /// inside ONE `SendObject` PTP transaction, so pausing mid-write would PIN the
    /// device session, the opposite of the read side.
    ///
    /// When `true`, the destination auto-yield arm probes
    /// [`foreground_pending`](Self::foreground_pending) on THIS (destination)
    /// volume, so a backend opting in must also implement that probe.
    ///
    /// `false` (default): the destination auto-yield arm is a no-op.
    fn supports_foreground_yield_as_destination(&self) -> bool {
        false
    }

    /// Has this volume's connection been PROVEN dead, as opposed to merely slow
    /// to answer?
    ///
    /// This is one of the two gates on the transfer watchdog's aggressive action:
    /// ending the wait on a task that has stopped moving (`transfer_probe_watchdog.rs`).
    /// ❌ Elapsed silence is NOT an answer to this question and must never be
    /// dressed up as one: a large write to a loaded spinning-disk NAS is
    /// legitimately slow, and killing it trades a rare wedge for frequent
    /// spurious failures, which is the worse bargain.
    ///
    /// **A `Dead` answer is evidence, NOT a licence to act.** Measured against a
    /// QNAP TS-464 (2026-08-02, smb2's live-hardware suite): under heavy write
    /// load an ECHO keepalive reported `2 answered, 1 unanswered` — a false
    /// `Dead` — while five consecutive idle runs reported `0 unanswered`. The
    /// verdict is least trustworthy exactly when a transfer is running, so the
    /// caller ANDs it with its own stillness window. ❌ Don't add a caller that
    /// acts on this answer alone.
    ///
    /// **`SmbVolume` answers from `smb2`'s own pollable reading**
    /// (`Connection::liveness`, 0.23.0+): `Dead` only when the keepalive is armed,
    /// a request is outstanding, and the server has put nothing at all on the wire
    /// past the liveness window, ECHO replies and the bytes of a slow response
    /// included; `Alive` when a byte landed inside that window; `None` otherwise.
    /// The mapping and why each arm is what it is:
    /// `crates/cmdr-smb/src/volume/liveness.rs`. Every other backend answers `None`, which is the honest answer for a
    /// client with no keepalive. ❌ Don't answer `Dead` from a missed probe, a
    /// slow response, or elapsed silence: only a reading that already tells slow
    /// from dead qualifies. Full reasoning:
    /// `crates/cmdr-operations/src/transfer/DETAILS.md` § "The watchdog ACTS".
    fn connection_liveness(&self) -> Option<ConnectionLiveness> {
        None
    }

    /// Payload bytes this volume's connection has received so far, counted as
    /// they land, the part of a response still arriving included. `None` for a
    /// backend with no connection to count, which is every backend but SMB.
    ///
    /// A RATE source, ❌ never progress: bytes inside a response that hasn't
    /// completed are unverified (a signature or AEAD tag covers the whole
    /// message), so crediting them to a byte bar would mean rolling it back when
    /// a frame fails. It's also CONNECTION-wide: every request on the connection
    /// shares one inbound stream, so with a listing and a copy in flight the
    /// count is theirs together.
    ///
    /// Only ever compared against an earlier reading of the same volume, and it
    /// can drop: a rebuilt session starts counting from zero. The transfer
    /// watchdog reads a drop as "no rate this tick"
    /// (`crates/cmdr-operations/src/transfer/transfer_probe_watchdog.rs`).
    fn connection_bytes_received(&self) -> Option<u64> {
        None
    }

    /// Whether a foreground op is currently pending on this volume's device.
    ///
    /// Polled once per chunk by `CheckpointStream` (cheap — an atomic load behind
    /// the device's priority gate). `MtpVolume` delegates to the connection
    /// manager's per-device gate; every other backend uses the default `false`,
    /// so they never trigger an auto-yield. See [`supports_foreground_yield`](Self::supports_foreground_yield).
    fn foreground_pending<'a>(&'a self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }

    /// Park until this volume's device is clear of foreground work.
    ///
    /// Called by `CheckpointStream`'s auto-yield arm to hold off the next read
    /// window: it waits here so the foreground listing/nav owns the device, then
    /// the checkpoint lets the next window proceed from the current offset.
    /// `MtpVolume` delegates to the per-device gate's `background_yield_point`
    /// (returns the instant the last foreground guard drops); every other backend
    /// uses the default no-op. See [`supports_foreground_yield`](Self::supports_foreground_yield).
    fn wait_until_foreground_idle<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Whether a write of exactly `length` to this volume sends all its bytes in
    /// ONE request, after the source stream has drained. On a share, a small
    /// upload.
    ///
    /// ❌ A `true` answer promises that no write handle is open on the far side
    /// while the source stream drains, so buffer the bytes first and commit in the
    /// one operation. The transfer layer leans on it twice: its foreground yield
    /// lets such an upload stand aside mid-drain, and its stall watchdog leaves
    /// the one request alone
    /// (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Small uploads").
    ///
    /// ❗ It says nothing about what a failure leaves: a server can carry such a
    /// request out in part, so the write is staged like any other, and
    /// [`write_and_land`](Self::write_and_land) saves it the landing's round trips.
    /// Only [`publishes_writes_whole`](Self::publishes_writes_whole) spares a write
    /// its staging.
    ///
    /// Answer with the SAME condition the write branches on. Default `false`.
    fn write_is_single_shot<'a>(&'a self, length: StreamLength) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        let _ = length;
        Box::pin(async { false })
    }

    /// Whether EVERY [`write_from_stream`](Self::write_from_stream) here is
    /// published whole by the protocol itself: the name shows nothing new until
    /// the write completes, a write that never completes leaves nothing at the
    /// name (not after a crash, a dropped connection, or a cancel), and a
    /// replacing write keeps the old content readable until the new is complete.
    /// An object store answers `true` (S3's PUT and multipart completion).
    ///
    /// The transfer layer then writes straight to the final name, a fresh file
    /// and a file→file Overwrite alike: staging there would buy nothing the
    /// protocol doesn't already give, and its landing rename can cost a full
    /// server-side copy plus a delete (`crates/cmdr-operations/src/transfer/volume/DETAILS.md`
    /// § "Whole-publish destinations").
    ///
    /// It isn't [`write_is_single_shot`](Self::write_is_single_shot): a request
    /// stays open on the server while the source drains, and the
    /// [`WriteMode::CreateNew`] refusal may be a check just before the write where
    /// the server has no atomic primitive.
    /// So the destination-side foreground yield and the stall watchdog keep
    /// reading `write_is_single_shot` alone.
    ///
    /// ❌ Answer `true` only when it holds for every size and both modes, by
    /// protocol, ❌ never by a backend's own cleanup: a cleanup doesn't run on a
    /// force-quit. Default `false`.
    fn publishes_writes_whole(&self) -> bool {
        false
    }

    /// Whether [`create_file`](Self::create_file) itself keeps a file that isn't whole yet off
    /// the name it was given, as far as the server allows: by protocol, or by staging it. `false`
    /// has the caller stage content that matters
    /// (`crates/cmdr-operations/src/create_numbered.rs`).
    fn create_file_stages_itself(&self) -> bool {
        self.publishes_writes_whole()
    }

    /// Whether an upload cut off mid-body may still LAND after the client gave
    /// up on it: the server reads the request on its own schedule and stores
    /// what arrived, so a delete sent right after the cut can come before the
    /// file exists and answer "not found". A WebDAV server does (`mod_dav_fs`
    /// keeps the truncated body). The transfer layer then asks the temp's name
    /// again a moment later, on its background cleanup pass
    /// (`crates/cmdr-operations/src/transfer/leftover_cleanup.rs`). Default
    /// `false`: a file handle a protocol opens before any byte (SMB, SFTP, a
    /// local disk) is gone once the write's own delete answered.
    fn cut_off_write_may_land_late(&self) -> bool {
        false
    }

    /// Writes data from a stream to the given path.
    ///
    /// `on_progress` receives structured byte progress after each chunk is
    /// written. Return `ControlFlow::Break(())` to cancel the transfer.
    ///
    /// # Arguments
    /// * `dest` - Destination path
    /// * `mode` - What to do with a file already at `dest` ([`WriteMode`])
    /// * `length` - Exact total size, or unknown for generated output
    /// * `stream` - Source data stream
    /// * `on_progress` - Progress callback; return `ControlFlow::Break(())` to cancel
    ///
    /// # `WriteMode::CreateNew` must not clobber
    ///
    /// Under [`WriteMode::CreateNew`] a file at `dest` is refused with
    /// `VolumeError::AlreadyExists` and left byte for byte, however late it
    /// arrived: the caller found the name free, and a file there now is another
    /// writer's. This matters most for a write that goes straight to the final
    /// name ([`publishes_writes_whole`](Self::publishes_writes_whole)), with no
    /// staged landing to refuse for it. Enforced by `conformance::assert_write_from_stream_create_new_refuses_to_clobber`.
    ///
    /// A refusal must also leave the backend's own cleanup alone: nothing at
    /// `dest` is ours, so a "delete the partial" arm must not fire on it.
    ///
    /// # Streaming requirement
    ///
    /// **Must stream.** Don't drain `stream` into a `Vec<u8>` before writing
    /// to the backend. A user copying an 8 GB file through this path would
    /// allocate 8 GB of RAM. Pull each chunk from `stream.next_chunk().await`
    /// and push it straight into the backend's streaming writer (smb2:
    /// `FileWriter`, mtp-rs: `upload_stream`) in the same loop. Holding the
    /// backend's session mutex across the source `next_chunk` awaits is
    /// fine. Different volumes use different mutexes, so there's no
    /// deadlock risk.
    ///
    /// Peak memory per transfer should be bounded by a small chunk buffer
    /// (~1 MiB) regardless of file size.
    ///
    /// # Returns
    ///
    /// The bytes written and what of the source's metadata the destination
    /// refused ([`StreamWritten`]): build it with
    /// [`StreamWritten::with_report`] from the apply's report, or
    /// [`StreamWritten::nothing_refused`] when nothing applied here can be
    /// refused alone. The copy's loss note counts the refusals.
    ///
    /// A backend whose listing reports a different modified time than
    /// [`get_metadata`](Self::get_metadata) MUST report the landed one
    /// ([`StreamWritten::landed_at`], [`LandedModified`]): the operation log
    /// reads a copied folder's times back from a listing otherwise, and the
    /// undo, rechecking with `get_metadata`, would keep every file as edited.
    /// Enforced by `conformance::assert_landed_time_agrees_with_get_metadata`.
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let _ = (dest, mode, length, stream, on_progress);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// [`write_from_stream`](Self::write_from_stream) to `temp`, a staged file, with the access of the
    /// file at `access_of`: the one it will replace, or land beside. For a volume that
    /// [`has_access_lists`](Self::has_access_lists).
    ///
    /// - ❗ `temp` has that access before its first byte goes out, so nobody the other file keeps out
    ///   ever reads it. An empty `stream` makes an empty file with it.
    /// - Where `temp` would let anybody do more, or could never be taken away again, the answer is
    ///   [`NotPublished::AccessWouldChange`]: nothing was uploaded and `temp` is gone. Where nobody
    ///   can tell, it's written and [`GivenAccess::unsure`] says so.
    /// - A dropped connection is that fault at every step, ❌ never "it has no access list".
    ///
    /// Default `NotSupported`.
    fn write_giving_access<'a>(
        &'a self,
        temp: &'a AppPath,
        mode: WriteMode,
        access_of: &'a AppPath,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<GivenAccess, NotPublished>> + Send + 'a>> {
        let _ = (temp, mode, access_of, length, stream, on_progress);
        Box::pin(async { Err(NotPublished::Volume(VolumeError::NotSupported)) })
    }

    /// Asks once more, with `temp` written and about to take its place, whether it still has the access
    /// of the file at `access_of`, whose list somebody may have changed during the upload. Then `temp`
    /// gets the new one. For a volume that [`has_access_lists`](Self::has_access_lists).
    ///
    /// Answers as [`write_giving_access`](Self::write_giving_access) does, except that on
    /// [`NotPublished::AccessWouldChange`] `temp` is still there, for the caller to take away.
    ///
    /// Default `NotSupported`.
    fn renew_access<'a>(
        &'a self,
        temp: &'a AppPath,
        access_of: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<GivenAccess, NotPublished>> + Send + 'a>> {
        let _ = (temp, access_of);
        Box::pin(async { Err(NotPublished::Volume(VolumeError::NotSupported)) })
    }

    /// Writes `stream` to `path` in one step, onto what `onto` allows and nothing else: an edited
    /// file's save on a volume that [`publishes_writes_whole`](Self::publishes_writes_whole), where a
    /// staged write's rename would be a copy and lose what the store keeps beside the bytes.
    ///
    /// - A replaced file keeps what it wears (its metadata, content type, storage class, tags, and who may
    ///   open it), and the server dates it. What the stream says of itself is ignored. What can't be
    ///   kept is refused before the write; what nobody can tell is [`PublishedFile::unsure`].
    /// - What's at the name is judged as close to the write as the server allows, which holds the
    ///   write to that very version where it can.
    /// - A cancel through `on_progress`, or a dropped connection, leaves the old file whole, and
    ///   nothing unfinished that a later sweep doesn't know of.
    /// - Answers the file as it landed: ❗ ours, even when somebody replaced it right after.
    ///
    /// Default `NotSupported`: everywhere else a save stages.
    fn publish_whole<'a>(
        &'a self,
        path: &'a AppPath,
        onto: PublishOnto<'a>,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<PublishedFile, NotPublished>> + Send + 'a>> {
        let _ = (path, onto, length, stream, on_progress);
        Box::pin(async { Err(NotPublished::Volume(VolumeError::NotSupported)) })
    }

    /// Writes `stream` to `temp`, a name the caller minted, and gives the file its
    /// `final_path`, which must be free, in as few round trips as the server
    /// allows. The caller asks it only about a write of known `length` that
    /// [`write_is_single_shot`](Self::write_is_single_shot) said yes to.
    ///
    /// ❗ `final_path` never holds part of the file, and nothing there is ever
    /// replaced. The one exception is a server that refuses the staged way
    /// because it lets nobody rename or delete: there the write goes to
    /// `final_path` itself under [`WriteMode::CreateNew`]'s rules
    /// ([`LandedWrite::Unstaged`]).
    ///
    /// Default: [`write_from_stream`](Self::write_from_stream) onto `temp`, for
    /// the caller to land.
    fn write_and_land<'a>(
        &'a self,
        temp: &'a AppPath,
        final_path: &'a AppPath,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<LandedWrite, VolumeError>> + Send + 'a>> {
        let _ = final_path;
        Box::pin(async move {
            self.write_from_stream(temp, WriteMode::CreateOrReplace, length, stream, on_progress)
                .await
                .map(LandedWrite::OnTemp)
        })
    }

    /// Whether [`continue_write_from_stream`](Self::continue_write_from_stream)
    /// carries a write on here. ❗ Saying yes is a promise about
    /// [`write_from_stream`](Self::write_from_stream) too: its
    /// [`StreamWriteProgress::continues_from`] names a CONTIGUOUS prefix of
    /// the target, every byte before it on disk, and a write that fails
    /// leaves that prefix in place. The engine continues from the last one it
    /// heard. A backend whose writes land in order reports its count
    /// ([`StreamWriteProgress::in_order`]); one whose writes land out of order
    /// reports a checkpoint it proved (SMB: a FLUSH after every WRITE before
    /// it was answered), and ❌ never its live count.
    ///
    /// Default `false`.
    fn continues_writes(&self) -> bool {
        false
    }

    /// Carries a [`write_from_stream`](Self::write_from_stream) that failed
    /// part-way on, into the same `target`, from byte `at`: the engine's own
    /// staged temp, which the failed write left holding at least `at` bytes.
    /// `stream` yields the file from `at` on, and `length` is the WHOLE file's.
    ///
    /// - Opens `target` without creating it, and refuses (any error but a
    ///   transport fault, `NotSupported` by convention) a target that's gone
    ///   or shorter than `at`. The engine then runs the file again from its
    ///   first byte.
    /// - Writes from `at` on, and leaves nothing past the file's last byte: a
    ///   byte past the last `continues_from` is one nobody proved (cut first,
    ///   or overwritten and the tail trimmed at the end, as SMB does).
    /// - Progress and the returned byte count are from the start of the file,
    ///   `at` included, and the metadata goes on exactly as
    ///   `write_from_stream` puts it.
    ///
    /// Only asked when [`continues_writes`](Self::continues_writes) says yes.
    /// Default `NotSupported`.
    fn continue_write_from_stream<'a>(
        &'a self,
        target: &'a AppPath,
        at: u64,
        length: StreamLength,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let _ = (target, at, length, stream, on_progress);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Makes every [`write_from_stream`](Self::write_from_stream) this volume
    /// answered `Ok` for durable on its device. A finished write is handed to
    /// the drive but may still sit in the drive's own cache, so a caller that is
    /// about to report a write done (or delete a moved source) runs this first
    /// and treats an `Err` as "not proven durable".
    ///
    /// The local disk runs its device barrier here, once for every file written
    /// since the last one (`cmdr_fs::durable::DeviceBarriers`), so a
    /// many-file copy never pays one per file. No default: a backend says whether
    /// its writes are on the drive or it only has the other end's word ([`Flushed`]).
    fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<Flushed, VolumeError>> + Send + '_>>;

    /// Copies one FILE from `from` to `to` inside THIS volume, without the bytes
    /// travelling through Cmdr.
    ///
    /// A pure optimization over `open_read_stream` + `write_from_stream`, for the
    /// backends whose server can copy for itself (SFTP's
    /// `copy-data@openssh.com`). Duplicating a large file inside one server
    /// otherwise sends it down the link and straight back up.
    ///
    /// Contract, all four parts load-bearing:
    ///
    /// - **Files only.** A directory source is the caller's to walk; this answers
    ///   for one file at a time so the walk keeps its conflict handling.
    /// - **`to` is created, or TRUNCATED if it exists**, exactly like
    ///   `write_from_stream`'s destination, so the caller's staging and
    ///   conflict-resolution temps work unchanged.
    /// - ❗ **The destination genuinely holds a byte-incomplete file while this
    ///   runs**, so the caller must stage it the way it stages a streamed write.
    /// - **Cancellation arrives as `ControlFlow::Break` from `on_progress`**, and
    ///   the implementation removes its partial before returning
    ///   [`VolumeError::Cancelled`].
    ///
    /// Returns bytes copied. Default `NotSupported`, and ❗ a caller MUST treat
    /// that as "do it the ordinary way" rather than as a failure: every backend
    /// answers it today, and a server that simply lacks the extension answers it
    /// at runtime.
    ///
    /// ❗ A backend that implements this also answers
    /// [`supports_copy_within`](Self::supports_copy_within), or the engine never
    /// asks it.
    fn copy_within<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        on_progress: &'a (dyn Fn(u64, u64) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<u64, VolumeError>> + Send + 'a>> {
        let _ = (from, to, on_progress);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    /// Copies one FILE from `from` on `source` to `to` here, without the bytes
    /// travelling through Cmdr: the transfer engine's one server-side-copy
    /// entry point, asked before every streamed file.
    ///
    /// `source` may be THIS volume, or another view of the same storage the
    /// backend can copy across (two S3 places of one account). ❗ The backend
    /// decides that from `source`'s concrete type and identity, ❌ never from a
    /// path: a copy on a server the source path doesn't belong to copies the
    /// wrong file, silently.
    ///
    /// `to` is written the way [`write_from_stream`](Self::write_from_stream)
    /// writes it under `mode`; a whole-publishing backend
    /// ([`publishes_writes_whole`](Self::publishes_writes_whole)) publishes the
    /// copy whole too, so the caller writes its final name. Cancellation comes
    /// through `progress`, and the backend removes its partial before
    /// answering [`VolumeError::Cancelled`].
    ///
    /// Returns what [`write_from_stream`](Self::write_from_stream) returns: the
    /// bytes copied, and the landed file's modified time when the backend knows
    /// it ([`StreamWritten::landed_at`]).
    ///
    /// `NotSupported` means "stream it instead", never a failure. Default:
    /// [`copy_within`](Self::copy_within) when
    /// [`may_copy_on_server_from`](Self::may_copy_on_server_from) holds and
    /// `mode` is `CreateOrReplace` (its contract truncates), else
    /// `NotSupported`.
    fn copy_on_server<'a>(
        &'a self,
        source: &'a dyn Volume,
        from: &'a AppPath,
        to: &'a AppPath,
        mode: WriteMode,
        progress: &'a dyn ServerCopyProgress,
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if mode.refuses_occupied() || !self.may_copy_on_server_from(source) {
                return Err(VolumeError::NotSupported);
            }
            self.copy_within(from, to, &|done, total| progress.advanced(done, total))
                .await
                .map(StreamWritten::nothing_refused)
        })
    }

    /// Whether [`copy_within`](Self::copy_within) is implemented here at all.
    /// Default `false`.
    ///
    /// A claim about the BACKEND: a server without the extension still answers
    /// `true` and refuses at runtime, which costs one wasted question per file.
    fn supports_copy_within(&self) -> bool {
        false
    }

    /// Whether [`copy_on_server`](Self::copy_on_server) from `source` CAN
    /// succeed, asked before the engine stages anything for it. `false` means it
    /// would certainly answer `NotSupported`; `true` means "ask", and it may
    /// still say no (a server lacking the extension, a provider that copies
    /// within one bucket only).
    ///
    /// ❗ No request and no I/O: it runs on an async worker, on the per-file hot
    /// path of every cross-volume copy. And ❌ a false `false` silently loses the fast path,
    /// so a backend that overrides `copy_on_server` overrides this too, from the
    /// same concrete-type-and-identity test, ❌ never a path.
    ///
    /// Default: `source` is this very volume instance and it
    /// [`supports_copy_within`](Self::supports_copy_within).
    fn may_copy_on_server_from(&self, source: &dyn Volume) -> bool {
        self.supports_copy_within() && std::ptr::addr_eq(self as *const Self, source as *const dyn Volume)
    }

    /// Whether [`write_at_offset`](Self::write_at_offset) is implemented here.
    /// Default `false`. A claim about the BACKEND, asked before any work that
    /// only pays off with it (a remote zip edit's server-side copy).
    fn supports_write_at_offset(&self) -> bool {
        false
    }

    /// Overwrites the existing FILE `target` from byte `at` on with `stream`'s
    /// bytes, keeping every byte before `at`. A remote zip edit that only adds
    /// copies the archive on the server ([`copy_within`](Self::copy_within)),
    /// then writes just its new tail with this (SMB: a writer opened at an
    /// offset), so the unchanged bytes never cross the network.
    ///
    /// Contract:
    ///
    /// - **Only into a temp the caller just made** (a staged write's): it may
    ///   create a `target` that's gone, so the caller checks the temp first.
    /// - ❗ **Nothing past the last written byte is cut.** The caller's write
    ///   reaches at least the file's old end (an archive's new tail always
    ///   does), or it leaves stale bytes behind.
    /// - **Streamed, never whole-buffered**, like
    ///   [`write_from_stream`](Self::write_from_stream).
    /// - `on_progress` gets the bytes written so far (from `at`); a
    ///   `ControlFlow::Break` stops the write with [`VolumeError::Cancelled`],
    ///   the partial left for the caller to abandon.
    ///
    /// Returns the bytes written. Default `NotSupported`, which a caller
    /// treats as "upload the whole file instead".
    fn write_at_offset<'a>(
        &'a self,
        target: &'a AppPath,
        at: u64,
        stream: Box<dyn VolumeReadStream>,
        on_progress: &'a (dyn Fn(u64) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<u64, VolumeError>> + Send + 'a>> {
        let _ = (target, at, stream, on_progress);
        Box::pin(async { Err(VolumeError::NotSupported) })
    }
}

/// Anchors a caller-supplied path at `root`, giving the absolute, root-anchored
/// form every backend accepts.
///
/// Cmdr's UI speaks two path dialects: a pane sends the absolute path it
/// displays (`/Volumes/testshare/photos`), while the transfer dialog's destination
/// box is volume-relative (`/photos`, because the volume is a separate
/// dropdown). Both are legitimate, and the difference is invisible to the
/// receiving backend: a leading `/` says nothing about which dialect this is.
///
/// So the CALLER anchors, once, at the point where it still knows which volume
/// the path belongs to, and the backends stay strict about what they accept.
/// `SmbVolume::to_smb_path` is the one that made the difference load-bearing: it
/// answers `NotFound` for an absolute path outside its mount rather than
/// guessing (a guess used to address a real file at the wrong place), so an
/// unanchored `/photos` failed a move into an SMB subfolder before any I/O.
///
/// The rules, in order:
///
/// - Every spelling of "the volume root" (empty, `.`, `/`) is `root` itself.
/// - A path already under `root` is returned untouched, matched by whole
///   COMPONENTS so the sibling mount `/Volumes/testshare-1` can't pass as being
///   under `/Volumes/testshare`.
/// - Anything else is volume-relative: its leading `/` (if any) goes, and the
///   rest hangs off `root`.
///
/// Idempotent by construction, which is what lets a call site anchor without
/// first asking which dialect it holds. A scheme-shaped root
/// (`mtp://device/storage`, which `Path::is_absolute` calls relative) anchors
/// the same way, because the rules never ask that question.
pub fn root_anchored(root: &Path, path: &Path) -> PathBuf {
    if path.as_os_str().is_empty() || path == Path::new(".") || path == Path::new("/") {
        return root.to_path_buf();
    }
    if path.starts_with(root) {
        return path.to_path_buf();
    }
    let rel = path.strip_prefix("/").unwrap_or(path);
    // A root spelled with `/` alone (a remote `sftp://…/srv`, an in-memory `/srv`, a
    // drive's app spelling `C:/x`) takes the rest with a `/`, as POSIX's `Path::join` did:
    // Windows' join put a `\` into it (`sftp://…/srv\photos`), which no remote root reads
    // back. A native root holding `\` keeps the native join.
    match (root.to_str(), rel.to_str()) {
        (Some(root_text), Some(rel_text)) if !root_text.contains('\\') && rel.is_relative() && !rel.has_root() => {
            if root_text.is_empty() || root_text.ends_with('/') {
                PathBuf::from(format!("{root_text}{rel_text}"))
            } else {
                PathBuf::from(format!("{root_text}/{rel_text}"))
            }
        }
        _ => root.join(rel),
    }
}

/// [`root_anchored`] for wire text and a typed root: the same three rules, answering a
/// canonical app path. The text is app spelling (a pane's path, the transfer dialog's
/// destination box), so its escapes are live.
///
/// - Every spelling of "the volume root" (empty, `.`, `/`, `//`) is `root` itself.
/// - Text that parses as a path on `root`'s volume ([`AppPath::is_on_volume`]: whole
///   names, a UNC server and share without case) is that path, normalized.
/// - Text that names a path on ANOTHER volume (its own scheme, drive, or UNC root, or a
///   folder beside this volume's root on the same server) is refused as
///   [`AnchorRefusal::OffVolume`], ❌ never hung off `root` as a chain of names.
/// - Anything else is volume-relative: its `/` and `.` names go, and the rest hangs off
///   `root`. A POSIX `/x` is volume-relative under every root (the transfer dialog's
///   spelling). `/` is the only separator, so a Windows host never reads a remote name's
///   `\` as one.
///
/// Where the `std::path` form passes a `..` through for the OS to resolve (off the volume,
/// past a symlink), this one refuses it, typed: a `..` is the volume's to answer
/// (`crates/cmdr-fs/DETAILS.md` § "Typed `..`: the volume answers it").
///
/// # Errors
///
/// [`AnchorRefusal::OffVolume`] for another volume's path, and
/// [`AnchorRefusal::NotAppPath`] for a `..` name ([`NotAnAppPath::DotName`]) or what
/// [`AppPath::join_relative`] refuses (a drive or UNC root takes no name holding `\`).
pub fn anchor_at_root(root: &AppPath, wire: &str) -> Result<AppPathBuf, AnchorRefusal> {
    let root = root.to_canonical()?;
    // A POSIX `/x` is also tried where the host reads only drives (the in-memory volume's
    // `/` root on Windows); against a drive root it's no path on that volume, so relative.
    if let Ok(path) = AppPathBuf::from_wire(wire).or_else(|_| AppPathBuf::parse(wire, PathFlavor::Posix)) {
        if path.is_on_volume(&root) {
            return Ok(path);
        }
        if path.kind() != PathKind::Posix {
            return Err(AnchorRefusal::OffVolume);
        }
    }
    let mut tail = String::with_capacity(wire.len());
    for name in wire.split('/') {
        match name {
            "" | "." => continue,
            ".." => return Err(NotAnAppPath::DotName.into()),
            _ => {}
        }
        if !tail.is_empty() {
            tail.push('/');
        }
        tail.push_str(name);
    }
    Ok(root.join_relative(RelativeAppPath::new(&tail)?)?)
}

/// Why [`anchor_at_root`] has no path on the volume for some wire text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorRefusal {
    /// The text is a path on another volume: a scheme, drive, or UNC path off this one.
    OffVolume,
    /// The text, or the path it hangs off the root, is no app path.
    NotAppPath(NotAnAppPath),
}

impl From<NotAnAppPath> for AnchorRefusal {
    fn from(why: NotAnAppPath) -> Self {
        Self::NotAppPath(why)
    }
}

// The shared data types live in `types` and the volume ID funnel in `ids`, both
// re-exported below so callers import `volume::VolumeError`,
// `volume::smb_volume_id`, etc.
pub mod app_paths;
mod bytes_stream;
mod capabilities;
mod channel_stream;
mod child_name;
mod connection;
mod connection_cell;
mod connection_reporter;
pub mod content_compare;
pub mod descent;
pub mod dot_dot;
pub mod eject;
pub mod eject_holders;
mod entry_kind;
mod error;
mod favorite_target;
mod flushed;
pub mod http_session;
mod ids;
mod in_memory;
mod landed_write;
pub mod link_walk;
pub mod listing_progress;
mod listing_tally;
pub mod liveness;
mod location;
mod locked_container;
pub mod mkdir_all;
pub mod mtp_ids;
mod node_identity;
mod off_switch;
mod password_locked;
pub mod patching;
pub mod path_grammar;
mod presence;
mod publish;
mod read_stream;
pub mod read_window;
mod real_path;
pub mod remote_paths;
mod retirement;
mod root_echo;
mod routed;
mod scan_boundary;
mod scan_listing_clock;
mod scan_outages;
mod scan_recorder;
pub mod scan_stop;
pub mod scan_walk;
pub mod secret_store;
pub mod server_side;
pub mod share_link;
mod source_version;
mod supported_dates;
pub mod tls;
mod transfer_hold;
mod transport_fault;
mod types;
mod unicode_forms;
mod unreadable_folders;
mod usb_speed;
pub mod windows_device_change;
pub mod windows_eject;
pub mod windows_volume_ids;
mod write_progress;
mod xattr_read_mode;

// Docs live in the file's own `//!` header. ❌ Never add an outer `///` here on
// top of it: rustdoc resolves the concatenated fragments in THIS module's scope,
// so the file's own inner-doc links to its items stop resolving.
pub mod canonical_root;
pub mod git_error;
pub mod published_locations;
pub mod smb_mount_source;

/// Typed, word-free classification of why a volume operation failed.
mod folder_twins;
pub mod friendly_error;

/// The safety promises every `Volume` implementation is asserted against, so a
/// backend can't quietly opt out of one. `any(test, feature = "testing")`, not
/// `cfg(test)`: the backends that need it most live in other crates.
#[cfg(any(test, feature = "testing"))]
pub mod conformance;

// Everything a backend needs from the application around it, as named seams.
pub mod host;

pub use bytes_stream::BytesReadStream;
pub use capabilities::VolumeCapabilities;
pub use channel_stream::ChannelReadStream;
pub use child_name::{ChildName, NameFlavor, NotAChildName};
pub use connection::{
    BackendKind, ConnectionState, DeviceReadiness, DeviceUnavailableReason, MountClass, SignInShape, SshAsk,
};
pub use connection_cell::{CellState, ConnectionCell};
pub use connection_reporter::{ConnectionReporter, ReportedState};
pub use entry_kind::EntryKind;
pub use error::{ErrnoField, LinkSignIn, VolumeError};
pub use favorite_target::{
    DeviceBackend, Discovered, Favorite, FavoriteReach, FavoriteTarget, FavoriteVolume, OnDisk, UnpluggedKind,
};
pub use flushed::Flushed;
pub use folder_twins::{FolderTwins, FoldersGo};
pub use ids::*;
pub use presence::Presence;
pub use publish::{GivenAccess, NotPublished, PublishOnto, PublishedFile, Unsure};
pub use real_path::RealPath;
pub use server_side::{RenameWork, ServerCopyProgress, SubtreeTally};
pub use share_link::{ShareLink, ShareLinkExpiry};
pub use source_version::{HttpEntityVersion, SourceVersion};
pub use supported_dates::SupportedDates;
// The app-path schemes live beside the translation they feed; re-exported here
// so callers keep `volume::sftp_app_root` and friends.
pub use in_memory::{
    AttributeWriteLie, HeldAt, InMemoryContent, InMemoryVolume, RandomReaderLog, SavedAccess, SubtreeTotals, TaggedBy,
};
pub use landed_write::{LandedWrite, UnstagedWrite};
pub use listing_tally::{ListingPhase, ListingProgress};
pub use location::{LocationCategory, LocationInfo, SERVERS_VOLUME_NAME};
pub use locked_container::LockedContainer;
pub use mkdir_all::{LeadsTo, MadeDirectories, MakesDirectories};
pub use node_identity::NodeIdentity;
pub use off_switch::{OffSwitch, SwitchesOff};
pub use password_locked::{PasswordForgotten, PasswordLocked, UnlockError, UnlockOutcome};
pub use patching::{PatchSource, patch_created, patch_deleted, patch_modified, patch_mutation, patch_renamed};
pub use read_stream::{ExtractStep, SequentialExtract, StoredProgress, VolumeRandomReader, VolumeReadStream};
pub use remote_paths::{
    RemoteRefuser, ServerPath, adb_app_root, adb_serial_of_path, nfs_app_root, refuser_of_path, s3_app_root,
    server_of_path, sftp_app_root, webdav_app_root, without_s3_key_ids,
};
pub use retirement::{Retirement, Retires, SelfHandle};
pub use root_echo::{RootEcho, root_echo};
pub use routed::{FolderRoutes, ResolvedVolume, RoutedKind};
pub use scan_boundary::{ScanBoundary, stopped as scan_stopped};
pub use scan_listing_clock::{ScanListingClock, ScanListingClockPause};
pub use scan_outages::{ScanOutages, ScanReadJudge, ScanReadNext};
pub use scan_recorder::ScanRecorder;
pub use scan_stop::{ScanStop, ScanStopSignal};
pub use scan_walk::{ScanSource, Walking, conflicts_against, fold_batch, scan_conflicts, scan_one, scan_trees};
pub use transfer_hold::TransferHold;
pub use transport_fault::TransportFault;
pub use types::*;
pub use unicode_forms::UnicodeForms;
pub use unreadable_folders::UnreadableFolders;
pub use usb_speed::UsbSpeed;
pub use write_progress::{StreamLength, StreamWriteProgress};
pub use xattr_read_mode::{XattrAnswer, XattrNames, XattrReadMode};

#[cfg(test)]
mod capabilities_test;
#[cfg(test)]
mod connection_cell_test;
#[cfg(test)]
mod connection_reporter_test;
#[cfg(test)]
mod entry_kind_test;
#[cfg(test)]
mod in_memory_attributes_test;
#[cfg(test)]
mod in_memory_dates_test;
#[cfg(test)]
mod in_memory_scan_test;
#[cfg(test)]
mod in_memory_stream_test;
#[cfg(test)]
mod in_memory_test;
#[cfg(test)]
mod link_walk_test;
#[cfg(test)]
mod list_alloc_ceiling_test;
#[cfg(test)]
mod listing_progress_test;
#[cfg(test)]
mod password_locked_test;
#[cfg(test)]
mod path_arithmetic_pin_test;
#[cfg(test)]
mod path_helper_pin_test;
#[cfg(test)]
mod path_order_pin_test;
#[cfg(test)]
mod read_window_test;
#[cfg(test)]
mod retirement_test;
#[cfg(test)]
mod root_anchored_path_test;
#[cfg(test)]
mod root_echo_test;
#[cfg(test)]
mod transport_fault_test;
