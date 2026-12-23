//! The entry a listing yields: [`FileEntry`], its Finder tags, and the icon-key
//! classifier its constructor runs.
//!
//! Every backend's `list_directory` returns these, and they cross the IPC
//! boundary verbatim, so the shape here is the frontend's contract.

use crate::app_path::{AppName, AppNameBuf, AppPath, AppPathBuf, NotAnAppPath};
use crate::file_identity::FileId;
use crate::volume::NotAChildName;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

/// Cache for uid→username resolution.
static OWNER_CACHE: LazyLock<RwLock<HashMap<u32, String>>> = LazyLock::new(|| RwLock::new(HashMap::new()));
/// Cache for gid→groupname resolution.
static GROUP_CACHE: LazyLock<RwLock<HashMap<u32, String>>> = LazyLock::new(|| RwLock::new(HashMap::new()));

/// Resolves a uid to a username, with caching.
pub fn get_owner_name(uid: u32) -> String {
    // Try read lock first
    if let Ok(cache) = OWNER_CACHE.read()
        && let Some(name) = cache.get(&uid)
    {
        return name.clone();
    }
    // Cache miss, resolve and store
    let name = user_name_of(uid).unwrap_or_else(|| uid.to_string());
    if let Ok(mut cache) = OWNER_CACHE.write() {
        cache.insert(uid, name.clone());
    }
    name
}

/// Resolves a gid to a group name, with caching.
pub fn get_group_name(gid: u32) -> String {
    if let Ok(cache) = GROUP_CACHE.read()
        && let Some(name) = cache.get(&gid)
    {
        return name.clone();
    }
    let name = group_name_of(gid).unwrap_or_else(|| gid.to_string());
    if let Ok(mut cache) = GROUP_CACHE.write() {
        cache.insert(gid, name.clone());
    }
    name
}

mod platform;
use platform::{group_name_of, user_name_of};

mod label;
#[cfg(test)]
mod label_test;
#[cfg(test)]
mod listed_flags_test;
#[cfg(test)]
mod listed_or_skipped_test;
mod native;
mod shown_size;
mod wire;
pub use shown_size::{ShownOnWire, ShownSizes, ShownSums, on_disk_differs};

/// Whether a name alone marks an entry hidden: a leading dot, the universal
/// Unix convention every backend understands with no I/O at all.
///
/// This is [`FileEntry::new`]'s default for [`FileEntry::is_hidden`], and the
/// whole answer for every backend except local POSIX (SMB, MTP, ADB, SFTP,
/// WebDAV, archive, git, in-memory). `LocalPosixVolume` ORs in two more macOS
/// mechanisms after construction: see `is_hidden`'s doc.
pub fn is_hidden_by_name(name: &str) -> bool {
    name.starts_with('.')
}

/// Generates icon ID based on file type, extension, and (for directories) the
/// folder's well-known path and package extension.
///
/// `path` is the entry's full path. It's used to detect the finite set of
/// special system folders (Downloads, Applications, the home folder, …) by
/// canonical path — NOT by name, since any folder can be named "Downloads". A
/// real special folder gets a bounded `special:{name}` key (Tier B); every other
/// directory keeps the shared `dir` icon (Tier A). Detection is a cheap path
/// comparison (no NSWorkspace, no TCC), so it's safe to run per entry.
///
/// Package/bundle directories (`Safari.app`, `Foo.bundle`, …) route to a
/// `pkg:{path}` key (Tier C) by `file_extension::is_listed_package`, a pure suffix
/// check on the name, also no I/O, so safe per entry. A package the list doesn't
/// know gets its key later, from `FileEntry::set_package`. Custom-icon folders
/// (the `kHasCustomIcon` xattr) are NOT detected here: that check is a
/// `getxattr` syscall, too costly to run for every entry in a 100k-directory
/// listing, so it's deferred to the visible-range fetch
/// (`icons::custom_folder_icon_ids`), which the frontend drives only for visible
/// directory rows.
///
/// A file this OS draws with its own icon (Windows: `tool.exe`, `Docs.lnk`, by
/// `file_extension::has_own_icon`, another pure name check) gets a `path:{path}`
/// key (`icons::own_icons`).
///
/// Symlinks (even to a special location) keep their `symlink-dir` icon: the link
/// badge is the salient signal, and following a symlink to classify it would
/// cost a syscall per entry.
pub fn get_icon_id(is_dir: bool, is_symlink: bool, name: &str, path: &str) -> String {
    if is_symlink {
        // Distinguish symlinks to directories vs files
        return if is_dir {
            "symlink-dir".to_string()
        } else {
            "symlink-file".to_string()
        };
    }
    if is_dir {
        if let Some(special_id) = crate::icons::special_folders::icon_id_for_row_path(path) {
            return special_id;
        }
        if crate::file_extension::is_listed_package(name) {
            return crate::icons::packages::package_icon_id(path);
        }
        return "dir".to_string();
    }
    if crate::file_extension::has_own_icon(name) {
        return crate::icons::own_icons::own_icon_id(path);
    }
    // Extract extension
    if let Some(ext) = crate::file_extension::os_extension(name) {
        return format!("ext:{}", ext.to_lowercase());
    }
    "file".to_string()
}

/// Which node a listed row is, as its listing named it ([`FileEntry::node_id`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListedNode {
    /// Device and node both (NFS: the export's `fsid` and the `fileid`).
    Whole(FileId),
    /// The node number alone, on the device of the folder that lists it (SMB:
    /// a listing names each row's index number but not the volume serial). A
    /// folder that isn't a link sits on its parent's volume: on Samba the serial
    /// is the share's, and a Windows folder on another volume is a mount point,
    /// which lists as a link.
    InFolder(u64),
}

impl ListedNode {
    /// The full id, given the id of the folder that listed this row: `None` for
    /// a bare node number when that folder's id is unknown.
    pub fn under(self, folder: Option<FileId>) -> Option<FileId> {
        match self {
            Self::Whole(id) => Some(id),
            Self::InFolder(node) => folder.map(|folder| FileId::from_parts(folder.device(), u128::from(node))),
        }
    }
}

/// Represents a file or directory entry with extended metadata.
///
/// Carries `Deserialize` because it nests in the typed `directory-diff` event
/// payload (`DiffChange.entry`), which must round-trip; it's otherwise a
/// Rust → frontend return type.
/// `None`/empty fields serialize as explicit `null` (no `skip_serializing_if`) so
/// specta's `validate_exported_command` accepts the type in Unified mode.
///
/// `Serialize` is hand-written over a borrowed mirror (`entry/wire.rs`) that fills
/// `shownSize` from [`FileEntry::shown_sizes`] at that moment.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    /// The entry's own filename (the last path component), in app spelling. On the wire,
    /// `name` is what the row shows ([`FileEntry::listed_name`]): its `label` when it has
    /// one, else this name's wire text ([`AppName::wire`]).
    pub name: AppNameBuf,
    /// What the row shows in place of its name when that isn't a file name: a git commit's
    /// `<short-sha> <subject>`, a stash's `stash@{N}: …`, a ref named `feature/foo`, a submodule
    /// named `libs/foo`, a device's or share's root row, a server on the Servers list. The wire
    /// sends it AS `name`, so `bindings.ts` and the frontend see no change, and
    /// [`FileEntry::listed_name`] reads it; `name` stays the path's own last name. A labeled row
    /// is no addressable file: ❌ never join its label onto a folder. Made by
    /// [`FileEntry::labeled`] (a commit row, whose flags read its sha, sets it after
    /// [`FileEntry::new`]). Backend-only otherwise: `Deserialize` leaves it `None`.
    #[serde(skip)]
    pub label: Option<String>,
    /// The entry's full path, in the namespace its volume reports: a listed row's own text,
    /// kept as the listed door read it (`AppPath::from_listed_row`), so a loose row (an
    /// archive's relative `dir/a.txt`, a remote root's trailing `/`) keeps its bytes on the
    /// wire ([`AppPath::wire`]).
    #[serde(deserialize_with = "row_path_from_text")]
    #[specta(type = String)]
    pub path: AppPathBuf,
    /// `true` for a directory (and for a symlink the backend resolved to one).
    pub is_directory: bool,
    /// `true` when the entry itself is a symlink.
    pub is_symlink: bool,
    /// `true` when a pane that isn't showing hidden files should leave this entry
    /// out.
    ///
    /// [`FileEntry::new`] defaults this to [`is_hidden_by_name`] (a leading dot),
    /// which is the whole answer for every backend except local POSIX.
    /// `LocalPosixVolume` additionally ORs in `UF_HIDDEN` (`st_flags`, what
    /// `chflags hidden` sets; macOS only, always `false` on Linux) and, at a
    /// volume root only, membership in that root's `/.hidden` file (Finder's
    /// legacy per-volume hide list, which is why `~/Library`, `/usr`, `/bin`,
    /// `/private`, and `/Volumes` are invisible in Finder despite carrying no
    /// dot). Both cost no extra I/O: the flag rides on the `stat`/`lstat` the
    /// listing already does, and `/.hidden` is read at most once per
    /// root-directory listing. The `com.apple.FinderInfo` `kIsInvisible` bit is
    /// deliberately excluded: it needs a `getxattr` per entry, too costly to run
    /// inline over a 100k-entry directory.
    pub is_hidden: bool,
    /// `true` when this entry is a file whose extension is a supported browsable
    /// archive (zip today). Computed extension-only at listing time — no per-file
    /// byte read, which would be a round-trip-per-file on a remote backend. It
    /// drives the frontend's Enter fork (navigate INTO the archive); the actual
    /// magic-byte confirmation happens once at navigation time in the routing
    /// layer. A directory named `foo.zip` is NOT an archive (its `is_directory`
    /// wins), so this is always `false` for directories.
    pub is_archive: bool,
    /// `true` for a macOS package (`Safari.app`, `Foo.bundle`, …): a directory
    /// Finder presents as one item. The listing sets it from the name
    /// ([`crate::file_extension::is_listed_package`], no I/O); for a dotted folder
    /// the list doesn't know, the app asks macOS once the row is visible and
    /// patches it in ([`FileEntry::set_package`]). It decides the row's extension
    /// (`file_extension::NameKind`), its `pkg:` icon, and its accessible kind. The
    /// frontend names the row a "package" for screen readers from this, ❌ never
    /// from the `pkg:` prefix of `icon_id`. Always `false` for a file or a symlink.
    pub is_package: bool,
    /// Logical size in bytes. `None` when the backend didn't stat it.
    pub size: Option<u64>,
    /// Physical size on disk in bytes (st_blocks * 512 on Unix, same as size on other platforms)
    pub physical_size: Option<u64>,
    /// Inode number, when known. Populated by `LocalPosixVolume` from
    /// `MetadataExt::ino()`; left `None` by MTP, SMB, and InMemory backends
    /// because their protocols have no inode concept. Consumed by the
    /// volume-aware delete / copy walkers to dedupe hardlinks the same way
    /// the local-FS walker does (see `seen_inodes` in
    /// `crates/cmdr-operations/src/scan.rs`). Non-local backends never produce
    /// hardlinks, so `None` is the safe default — the dedup loop just treats
    /// every entry as a unique inode.
    pub inode: Option<u64>,
    /// Which node this row is on its server, as the listing named it: what a
    /// walk's loop guard (`crate::volume::descent`) compares, so a folder link
    /// back up its own path stops on the first lap without a round trip per
    /// folder. Filled by the network backends whose listings name nodes (SMB's
    /// index numbers, NFS's `fsid` + `fileid`), and for the FILES of a share
    /// macOS mounted, where the listing engine tells one file's two Unicode
    /// spellings from two files by it; `None` everywhere else.
    ///
    /// ❌ Never read it as hardlink dedup: that's `inode`, a different promise.
    /// For a link the listing marks (`is_symlink`) it names the link itself, ❌
    /// never the folder it reaches. Backend-internal, so it never crosses IPC.
    #[serde(skip)]
    pub node_id: Option<ListedNode>,
    /// Last-modified time, Unix seconds.
    pub modified_at: Option<u64>,
    /// Creation time, Unix seconds. Filled only where the volume's
    /// `Volume::supported_dates` claims it.
    pub created_at: Option<u64>,
    /// When the entry was added to its current folder, Unix seconds (macOS
    /// APFS and HFS+ only). Filled only where the volume's
    /// `Volume::supported_dates` claims it.
    pub added_at: Option<u64>,
    /// POSIX mode bits. `0` when the backend has no permission concept.
    pub permissions: u32,
    /// Owning user name, resolved from the uid. Empty when unknown.
    pub owner: String,
    /// Owning group name, resolved from the gid. Empty when unknown.
    pub group: String,
    /// The icon key the frontend resolves to a real image. See [`get_icon_id`].
    pub icon_id: String,
    /// macOS Finder tags (`com.apple.metadata:_kMDItemUserTags`). Empty in the
    /// core listing; filled by the deferred, visible-range-first `enrich_tags`
    /// pass (a `getxattr` per path, too costly to run inline over a 100k-dir).
    /// Survives unrelated watcher re-stats via carry-forward (see `caching.rs`).
    pub tags: Vec<TagRef>,
    /// Recursive size in bytes (from drive index, None if not indexed)
    pub recursive_size: Option<u64>,
    /// Recursive physical size on disk in bytes (from drive index, None if not indexed)
    pub recursive_physical_size: Option<u64>,
    /// Recursive file count (from drive index, None if not indexed)
    pub recursive_file_count: Option<u64>,
    /// Recursive dir count (from drive index, None if not indexed)
    pub recursive_dir_count: Option<u64>,
    /// True when the subtree contains symlinks (whose content is omitted from the
    /// recursive size). Drives the "size omits symlinked content" hint in the UI.
    /// `None` when the directory isn't indexed yet.
    pub recursive_has_symlinks: Option<bool>,
    /// Whether `recursive_size` is an exact total (`true`) or a lower bound
    /// (`false`). Derived backend-side from the subtree's `min_subtree_epoch`
    /// (`> 0` ⇒ fully covered ⇒ exact). The frontend never sees raw epochs: it
    /// renders an exact size when `true`, a `≥` lower bound (or `—` when the
    /// size is 0) when `false`. `None` when the directory isn't indexed yet. See
    /// the "Honest sizes" model in `indexing/DETAILS.md`.
    pub recursive_size_complete: Option<bool>,
    /// Whether the (exact) `recursive_size` was computed at an older volume epoch
    /// than the current one, so it's accurate-but-stale (the subtree hasn't been
    /// re-listed since a continuity break). Only meaningful when
    /// `recursive_size_complete` is `true`; drives the muted "stale" treatment.
    /// `None` when the directory isn't indexed yet.
    pub recursive_size_stale: Option<bool>,
    /// When set on a virtual entry, the frontend navigates to this path instead
    /// of treating the entry as a normal directory listing. Currently set on
    /// `worktrees/` and `submodules/` entries inside the git portal so they
    /// open their working dir directly. The field lives on the base
    /// `FileEntry` schema so every consumer (frontend list views, MCP
    /// `cmdr://state`, drag-drop, copy preview, Brief/Full renderers) carries
    /// it for free.
    pub redirect_to_path: Option<String>,
    /// What a virtual git entry's Size cell states, as a fact rather than a
    /// sentence: an ahead/behind pair, a count, a pinned commit. The frontend
    /// words it from the message catalog (cell text plus the tooltip that
    /// doubles as the aria-label), so it reads in the user's own language.
    /// `size` keeps the within-category numeric sort key (ahead-count for
    /// branches, files-changed for commits, item count for category roots);
    /// cross-category Size sorting is meaningless, and that's an honest
    /// tradeoff. `None` on every non-portal entry.
    pub git_meta: Option<crate::git_meta::GitEntryMeta>,
    /// What a restic snapshot's folder row (a dated one, or `latest`) says about
    /// its backup: the host it ran on, its tags, and the paths it saved. Facts
    /// only; the frontend words them. `None` on every other entry.
    pub restic_meta: Option<crate::restic_meta::ResticSnapshotMeta>,
    /// What a share row on a server's share list (`smb://<server>`) says about its
    /// share: the server's description of it, shown as the server set it. `None` on
    /// every other entry.
    pub share_meta: Option<crate::share_meta::ShareMeta>,
    /// What a server's row on the Servers list (`smb://` on the `network` volume)
    /// says about its server: protocol, address, status, account, and the row's own
    /// id. Facts only; the frontend words them. `None` on every other entry.
    pub server_meta: Option<crate::server_meta::ServerMeta>,
    /// `true` for a file whose bytes sit in a cold storage class and can't be
    /// read until someone restores them: S3 Glacier Flexible Retrieval or Deep
    /// Archive, from the listing's `StorageClass`. The pane shows it as
    /// "archived" (the internals say "cold storage" because `is_archive`
    /// already means a zip), and a read answers `VolumeError::ColdStorage`.
    /// A restored object still lists as archived: the listing can't tell.
    /// `false` on every other backend.
    pub in_cold_storage: bool,
    /// The attribute flags this row's own listing reported (`None` where its backend lists none, or a
    /// local row wears none): BSD user flags on a local macOS row, DOS attributes on an SMB row.
    /// Filled at no extra I/O, from the stat or directory record the listing already read. The
    /// wire omits it when `None`, so a plain row pays no bytes. Backend-owned: ❌ never carried
    /// forward, a watcher re-stat reads fresh ones.
    #[serde(default)]
    pub listed_flags: Option<crate::metadata::ListedFlags>,
    /// What the row's Size cell shows under each "Size display" setting (a
    /// folder's from its recursive sizes), plus whether its two sizes differ
    /// enough to warn. The frontend picks the field its setting names and
    /// decides nothing. Derived at serialization, never stored: in Rust, read
    /// [`FileEntry::shown_sizes`].
    #[specta(type = ShownSizes)]
    pub shown_size: ShownOnWire,
}

/// `FileEntry.path` read back from its wire text through the listed-row door, the exact
/// inverse of [`AppPath::wire`] for a row's text, so a `DiffChange.entry` round-trips byte for
/// byte, a loose row included (`AppPathBuf`'s own `Deserialize` would normalize it).
fn row_path_from_text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<AppPathBuf, D::Error> {
    use serde::de::Error as _;
    let text = String::deserialize(deserializer)?;
    AppPath::from_listed_row(&text)
        .map(Cow::into_owned)
        .map_err(D::Error::custom)
}

/// A row's text the listed doors refuse ([`FileEntry::from_listed_text`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotARow {
    /// The name isn't one plain name: empty, `.`, `..`, a `/`, or a NUL.
    #[error("the row's name isn't one plain name: {0}")]
    Name(NotAChildName),
    /// The path is empty or climbs (`..`).
    #[error("the row's path isn't one: {0}")]
    Path(NotAnAppPath),
}

impl NotARow {
    /// The refusal as the `VolumeError` a one-row answer (a `get_metadata`, a `stat`) returns:
    /// `InvalidName`, the walk's own answer for a listed name that isn't one plain name. A
    /// path's refusal carries fixed words, ❌ never the path's text, which would log unmarked.
    pub fn into_volume_error(self) -> crate::volume::VolumeError {
        match self {
            Self::Name(name) => name.into(),
            Self::Path(_) => crate::volume::VolumeError::InvalidName("the row's path isn't one".into()),
        }
    }

    /// Counts and logs this refusal as a LISTING's skip of the row spelled `name` at `path`
    /// (loud rule 2's counted skip, [`skipped_listed_rows`]): for a listing whose row builder
    /// returns `Result<FileEntry, NotARow>`, as
    /// `let Ok(row) = build(…).inspect_err(|why| why.skip_listed(name, path)) else { continue };`.
    /// [`FileEntry::listed_or_skipped`] is the same for a listing holding the row's text.
    pub fn skip_listed(&self, name: &str, path: &str) {
        SKIPPED_LISTED_ROWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let which = match self {
            Self::Name(_) => "name",
            Self::Path(_) => "path",
        };
        log::warn!(
            "Skipped a listed row whose {which} no row can hold: name={:?} path={:?}",
            crate::log_private::LogPrivate::name(name),
            crate::log_private::LogPrivate::path(path),
        );
    }
}

/// How many listed rows [`NotARow::skip_listed`] counted since the process started.
static SKIPPED_LISTED_ROWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many listed rows the doors refused and a listing skipped ([`NotARow::skip_listed`]) since
/// the process started: the count of loud rule 2's skips at a listing.
pub fn skipped_listed_rows() -> u64 {
    SKIPPED_LISTED_ROWS.load(std::sync::atomic::Ordering::Relaxed)
}

/// The flags a row's name decides, from the text it shows: its icon key, whether it's a
/// browsable archive (extension-only, and never for a directory: a folder named `foo.zip` is
/// browsed as itself), a package, or hidden by name.
pub(super) fn name_flags(is_dir: bool, is_symlink: bool, name: &str, path: &str) -> (String, bool, bool, bool) {
    (
        get_icon_id(is_dir, is_symlink, name, path),
        !is_dir && crate::archive_format::has_supported_archive_extension(name),
        is_dir && !is_symlink && crate::file_extension::is_listed_package(name),
        is_hidden_by_name(name),
    )
}

impl FileEntry {
    /// Creates a `FileEntry` with the four essential fields set and everything else defaulted.
    pub fn new(name: AppNameBuf, path: AppPathBuf, is_dir: bool, is_symlink: bool) -> Self {
        let (icon_id, is_archive, is_package, is_hidden) = name_flags(is_dir, is_symlink, &name.wire(), &path.wire());
        Self {
            icon_id,
            is_archive,
            is_package,
            is_hidden,
            name,
            label: None,
            path,
            is_directory: is_dir,
            is_symlink,
            size: None,
            physical_size: None,
            inode: None,
            node_id: None,
            modified_at: None,
            created_at: None,
            added_at: None,
            permissions: 0,
            owner: String::new(),
            group: String::new(),
            tags: Vec::new(),
            recursive_size: None,
            recursive_physical_size: None,
            recursive_file_count: None,
            recursive_dir_count: None,
            recursive_has_symlinks: None,
            recursive_size_complete: None,
            recursive_size_stale: None,
            redirect_to_path: None,
            git_meta: None,
            restic_meta: None,
            share_meta: None,
            server_meta: None,
            in_cold_storage: false,
            listed_flags: None,
            shown_size: ShownOnWire,
        }
    }

    /// [`Self::new`] from a row's TEXT, read through the listed doors
    /// (`AppName::from_listed_text`, `AppPath::from_listed_row`), so the row's wire text is the
    /// text given, byte for byte. For a site that holds a row's name and path as text; a site
    /// holding typed values calls [`Self::new`].
    ///
    /// # Errors
    ///
    /// [`NotARow`] for a name that isn't one plain name, or a path that's empty or climbs.
    pub fn from_listed_text(name: &str, path: &str, is_dir: bool, is_symlink: bool) -> Result<Self, NotARow> {
        let name = AppName::from_listed_text(name).map_err(NotARow::Name)?.into_owned();
        let path = AppPath::from_listed_row(path).map_err(NotARow::Path)?.into_owned();
        Ok(Self::new(name, path, is_dir, is_symlink))
    }

    /// [`Self::from_listed_text`] for one row of a backend's LISTING: a row no row can hold (a
    /// hostile server's `..`, a name holding a `/`) is skipped, counted
    /// ([`skipped_listed_rows`]), and logged, ❌ never failing the whole folder. Never lossy past
    /// the OS boundary, so a counted skip (`crates/cmdr-fs/DETAILS.md` § "App paths"); the walk's own refusal stays behind it as
    /// defense in depth. A one-row answer takes [`Self::from_listed_text`] and
    /// [`NotARow::into_volume_error`] instead.
    pub fn listed_or_skipped(name: &str, path: &str, is_dir: bool, is_symlink: bool) -> Option<Self> {
        Self::from_listed_text(name, path, is_dir, is_symlink)
            .inspect_err(|why| why.skip_listed(name, path))
            .ok()
    }

    /// [`Self::from_listed_text`] for a test's row, which panics on a name or path the doors
    /// refuse, so a converted cell can't silently test a different row.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_row(name: impl AsRef<str>, path: impl AsRef<str>, is_dir: bool, is_symlink: bool) -> Self {
        let (name, path) = (name.as_ref(), path.as_ref());
        Self::from_listed_text(name, path, is_dir, is_symlink)
            .unwrap_or_else(|why| panic!("test_row({name:?}, {path:?}) is no listed row: {why}"))
    }

    /// [`Self::test_row`] named by its path's last name: for a cell whose rows matter only by
    /// path (a volume built [`with_entries`](crate::volume::InMemoryVolume::with_entries) to
    /// answer `canonicalize`), where the row used to carry an empty placeholder name, which no
    /// row can hold now. Panics at a root, which has no last name.
    #[cfg(any(test, feature = "testing"))]
    pub fn test_at(path: impl AsRef<str>, is_dir: bool, is_symlink: bool) -> Self {
        let path = path.as_ref();
        let name = path
            .rsplit('/')
            .find(|name| !name.is_empty() && !name.ends_with(':'))
            .unwrap_or_else(|| panic!("test_at({path:?}): a root has no name to list it by"));
        Self::test_row(name, path, is_dir, is_symlink)
    }

    /// What this row's Size cell shows under each "Size display" setting: a
    /// folder's recursive sizes, a file's own ([`ShownSizes::of`] is the rule).
    pub fn shown_sizes(&self) -> ShownSizes {
        if self.is_directory {
            ShownSizes::of(self.recursive_size, self.recursive_physical_size)
        } else {
            ShownSizes::of(self.size, self.physical_size)
        }
    }

    /// Which of file, folder, or package this entry's name is, for
    /// `file_extension::extension_of`.
    pub fn name_kind(&self) -> crate::file_extension::NameKind {
        crate::file_extension::NameKind::of(self.is_directory, self.is_package)
    }

    /// Records what macOS said about whether this folder is a package, and
    /// moves its icon to match: a `pkg:` key when it is, the name's own icon
    /// when it isn't. A file or a symlink never becomes one, the way
    /// [`FileEntry::new`] never makes one. Returns whether anything changed.
    pub fn set_package(&mut self, is_package: bool) -> bool {
        let is_package = is_package && self.is_directory && !self.is_symlink;
        if self.is_package == is_package {
            return false;
        }
        self.is_package = is_package;
        self.icon_id = if is_package {
            crate::icons::packages::package_icon_id(&self.path.wire())
        } else {
            get_icon_id(
                self.is_directory,
                self.is_symlink,
                &self.listed_name(),
                &self.path.wire(),
            )
        };
        true
    }
}

#[cfg(test)]
mod icon_id_tests {
    use super::*;

    // `special:*` routing is a macOS concept (Linux falls back to the XDG theme
    // path and never classifies special folders), and the standard-location
    // resolvers (`dirs::download_dir`, …) return `None` in a headless Linux CI
    // container with no XDG user-dirs configured. So the test that asserts a
    // `special:*` id is macOS-only; the OS-neutral routing tests use fixed paths
    // and never depend on a `dirs::*` resolver returning `Some`.

    #[test]
    fn plain_directory_gets_the_generic_dir_icon() {
        assert_eq!(get_icon_id(true, false, "foo", "/some/where/Projects/foo"), "dir");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn real_downloads_folder_gets_the_special_key() {
        let downloads = dirs::download_dir().expect("download_dir resolves");
        assert_eq!(
            get_icon_id(true, false, "Downloads", &downloads.to_string_lossy()),
            "special:downloads"
        );
    }

    #[test]
    fn a_folder_merely_named_downloads_elsewhere_stays_generic() {
        let fake = "/some/where/Projects/Downloads";
        assert_eq!(get_icon_id(true, false, "Downloads", fake), "dir");
    }

    #[test]
    fn a_symlink_to_a_special_path_keeps_the_symlink_dir_icon() {
        // Symlinks keep the link badge; we don't promote them to `special:*`. The
        // symlink branch short-circuits before any special-path lookup, so a fixed
        // path is enough and this holds on every platform.
        assert_eq!(
            get_icon_id(true, true, "Downloads", "/some/where/Downloads"),
            "symlink-dir"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_bundle_gets_a_pkg_key() {
        assert_eq!(
            get_icon_id(true, false, "Safari.app", "/Applications/Safari.app"),
            "pkg:/Applications/Safari.app"
        );
    }

    #[test]
    fn a_plain_folder_with_a_dot_is_not_a_package() {
        assert_eq!(get_icon_id(true, false, "my.project", "/Users/x/my.project"), "dir");
    }

    #[test]
    fn a_symlink_to_an_app_bundle_keeps_the_symlink_dir_icon() {
        assert_eq!(
            get_icon_id(true, true, "Safari.app", "/Applications/Safari.app"),
            "symlink-dir"
        );
    }

    #[test]
    fn a_file_named_like_a_bundle_routes_by_extension_not_pkg() {
        // A regular file "thing.app" (not a directory) is just an `ext:app` file.
        assert_eq!(get_icon_id(false, false, "thing.app", "/tmp/thing.app"), "ext:app");
    }

    #[test]
    fn files_are_unaffected_by_special_folder_detection() {
        // A file (not a directory) always routes by extension, never to `special:*`
        // — the file branch runs after the dir branch, so even a file sitting
        // inside a special folder gets `ext:*`. A fixed path keeps this OS-neutral.
        assert_eq!(
            get_icon_id(false, false, "notes.txt", "/some/where/Downloads/notes.txt"),
            "ext:txt"
        );
    }

    /// A program, shortcut, or icon file is drawn with its own icon on Windows, so its key
    /// is its path; everything else, folders and links included, keeps its usual key.
    #[cfg(target_os = "windows")]
    #[test]
    fn on_windows_a_file_with_its_own_icon_gets_a_path_key() {
        assert_eq!(
            get_icon_id(false, false, "tool.exe", "C:/Tools/tool.exe"),
            "path:C:/Tools/tool.exe"
        );
        assert_eq!(
            get_icon_id(false, false, "Docs.LNK", "C:/x/Docs.LNK"),
            "path:C:/x/Docs.LNK"
        );
        assert_eq!(
            get_icon_id(false, false, "a.ico", "//nas/share/a.ico"),
            "path://nas/share/a.ico"
        );
        assert_eq!(get_icon_id(false, false, "notes.txt", "C:/x/notes.txt"), "ext:txt");
        assert_eq!(get_icon_id(true, false, "odd.exe", "C:/x/odd.exe"), "dir");
        assert_eq!(get_icon_id(false, true, "link.exe", "C:/x/link.exe"), "symlink-file");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn off_windows_a_program_file_routes_by_its_extension() {
        assert_eq!(get_icon_id(false, false, "tool.exe", "/tmp/tool.exe"), "ext:exe");
        assert_eq!(get_icon_id(false, false, "Docs.lnk", "/tmp/Docs.lnk"), "ext:lnk");
    }
}

#[cfg(test)]
mod listed_node_tests {
    use super::*;

    #[test]
    fn a_whole_node_needs_no_folder() {
        let id = FileId::from_stored(7, 42);
        assert_eq!(ListedNode::Whole(id).under(None), Some(id));
    }

    #[test]
    fn a_bare_node_takes_its_folders_device() {
        let folder = FileId::from_stored(7, 1);
        assert_eq!(
            ListedNode::InFolder(42).under(Some(folder)),
            Some(FileId::from_stored(7, 42))
        );
        assert_eq!(ListedNode::InFolder(42).under(None), None, "no folder, no device");
    }
}

#[cfg(test)]
mod is_package_tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, is_symlink: bool) -> FileEntry {
        FileEntry::test_row(name, format!("/Applications/{name}"), is_dir, is_symlink)
    }

    // Packages are macOS-only (`file_extension::folder_names_make_packages`).
    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_bundle_directory_is_a_package() {
        assert!(entry("Safari.app", true, false).is_package);
        assert!(entry("Cocoa.framework", true, false).is_package);
    }

    #[test]
    fn plain_folders_files_and_symlinks_are_not_packages() {
        assert!(!entry("Documents", true, false).is_package);
        // A file named like a bundle is a file.
        assert!(!entry("thing.app", false, false).is_package);
        // A symlink to a bundle reads as a symlink, the way its icon does.
        assert!(!entry("Safari.app", true, true).is_package);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn every_listed_suffix_makes_a_package_with_a_pkg_icon() {
        // The listing, the icon, and the extension rule read ONE list.
        for ext in crate::file_extension::PACKAGE_EXTENSIONS {
            let bundle = entry(&format!("Thing.{ext}"), true, false);
            assert!(bundle.is_package, "{ext}");
            assert_eq!(bundle.icon_id, format!("pkg:/Applications/Thing.{ext}"));
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn off_macos_a_bundle_named_folder_is_a_plain_folder() {
        let folder = entry("Safari.app", true, false);
        assert!(!folder.is_package);
        assert_eq!(folder.icon_id, "dir");
    }

    #[test]
    fn set_package_moves_the_icon_both_ways() {
        let mut bundle = entry("Sketch.myBundle", true, false);
        assert!(!bundle.is_package);
        assert_eq!(bundle.icon_id, "dir");

        assert!(bundle.set_package(true));
        assert!(bundle.is_package);
        assert_eq!(bundle.icon_id, "pkg:/Applications/Sketch.myBundle");
        assert_eq!(bundle.name_kind(), crate::file_extension::NameKind::Package);
        assert!(!bundle.set_package(true), "no change the second time");

        assert!(bundle.set_package(false));
        assert!(!bundle.is_package);
        assert_eq!(bundle.icon_id, "dir");
    }

    #[test]
    fn set_package_never_makes_a_file_or_a_symlink_one() {
        let mut file = entry("Sketch.myBundle", false, false);
        assert!(!file.set_package(true));
        assert!(!file.is_package);
        let mut link = entry("Sketch.myBundle", true, true);
        assert!(!link.set_package(true));
        assert_eq!(link.icon_id, "symlink-dir");
    }
}

/// The extended attribute Finder keeps a file's tags in, a binary plist of
/// `"Name\nN"` strings. The app's codec reads and writes it; the rollback of a tag
/// write treats it as opaque bytes.
pub const FINDER_TAGS_XATTR: &str = "com.apple.metadata:_kMDItemUserTags";

/// One file's [`FINDER_TAGS_XATTR`] value around a tag write, as raw bytes: what
/// the operation log journals so the write can be undone exactly.
///
/// `before` is the value the file carried (every tag, colorless ones too), or the
/// empty-array plist when it carried none: a restore writes it back rather than
/// removing the attribute, since a QNAP keeps an attribute it's told to delete.
/// `after` is what the write left, so the undo can tell a file someone retagged
/// since (it no longer reads `after`) and leave it alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagsChange {
    /// The value before the write.
    pub before: Vec<u8>,
    /// The value the write left.
    pub after: Vec<u8>,
}

/// A Finder tag: a name plus a color index. Parsed from the per-file
/// `com.apple.metadata:_kMDItemUserTags` xattr, where each entry is `"Name\nN"`.
///
/// Color index: `0` = none (a named, dotless tag); `1` grey, `2` green,
/// `3` purple, `4` blue, `5` yellow, `6` red, `7` orange. The per-file xattr is
/// the display source of truth — Finder rewrites every file's xattr when a tag
/// is recolored, so we never consult the system tag registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TagRef {
    /// The tag's name as Finder shows it.
    pub name: String,
    /// Finder's color index: `0` none, `1` grey, `2` green, `3` purple, `4` blue,
    /// `5` yellow, `6` red, `7` orange.
    pub color: u8,
}
