//! New-folder / new-file creation and the managed create mutations.
//!
//! The command layer (`commands/file_system/write_ops.rs`) is a thin
//! pass-through: it expands tilde, resolves the `volume_id`, runs
//! `create_directory_managed` / `create_file_managed` detached under its reply
//! deadline (`mutation_reply.rs`: `Done`, the typed `MutationError`, or
//! `StillRunning` with a settle event later). All the logic lives here per "smart
//! backend / thin frontend"; the backend never names the command layer or
//! `expand_tilde`.
//!
//! Create is a managed instant op: the mutation runs inside
//! `manager::run_instant`, so it registers a `Running` record + marks its volume
//! busy (eject guard) for its duration, yet still runs inline and returns the new
//! path to its caller. It does NOT reserve a lane or queue behind transfers (see
//! `manager::run_instant`). There's no inner timeout: the work runs to its own
//! end, and the `InstantTaskGuard` releases the busy set even on a panic.
//!
//! The instant listing update (`patch_listings_after_create` /
//! `should_emit_synthetic_diff`) lives here, co-located with the create op it
//! serves: it's the listing-cache half of "a new entry appeared", and keeping it
//! next to the create keeps the command a pure pass-through.

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder};
use std::path::Path;
#[cfg(any(test, feature = "testing"))]
use std::path::PathBuf;
use std::sync::Arc;

use super::Operations;
use super::archive_edit::{self, ArchiveEditRequest};
use super::created_kind::CreatedKind;
use super::host::{EngineHost, InstantMutationFact, InstantOp, InstantTarget};
use super::instant_outage::{InstantWait, instant_announce};
use super::look_alike::{NewEntry, place_new_entry};
use super::manager::{OperationDescriptor, OperationSummaryText};
use super::mutation_error::MutationError;
use super::routed_writes::route_serving;
use super::twin_names::refuse_unreachable_look_alike;
use super::types::{ReadOnlySide, WriteOperationType};
use cmdr_archive::mutator::{AddEntry, AddSource, Changeset};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{MutationEvent, Volume, VolumeId, root_volume_id, root_volume_id_ref};
use cmdr_operation_log::types::OperationId;

/// What a managed create answered, so a caller never guesses from a string which of the two it got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// The entry exists: its app path.
    Created(String),
    /// The parent is inside a zip, so the create is an archive edit running as its own operation:
    /// that operation's id. Nothing exists yet.
    ArchiveEditStarted(String),
}

impl CreateOutcome {
    /// The one string the outcome carries (a path, or the edit's operation id), for a surface that
    /// has no use for the difference (the window's reply, a test door).
    pub fn into_text(self) -> String {
        match self {
            Self::Created(text) | Self::ArchiveEditStarted(text) => text,
        }
    }
}

/// Whether a routed archive add creates a directory entry or an empty file.
enum ArchiveEntryKind {
    Dir,
    File,
}

/// Parent-aware "does this create target land at or inside a `.zip`?" — the
/// routing gate for `create_directory_managed` / `create_file_managed`. `None`
/// volume means the local `"root"` drive. Uses `path_crosses` (not
/// `path_is_inside`) because the parent can BE the `.zip` file itself (creating an
/// entry at the archive root).
async fn parent_crosses_archive_boundary(host: &EngineHost, volume_id: Option<&VolumeId>, parent: &AppPath) -> bool {
    host.volumes()
        .path_crosses_archive_boundary(volume_id.unwrap_or(root_volume_id_ref()), parent)
        .await
}

/// Refuses a new entry inside a repo's `.git/<category>/` trees: the portal
/// serves them read-only, and the drive underneath would get a real entry in the
/// repository's `.git` folder (`routed_writes.rs`). An in-zip parent never gets
/// here: the archive gate above routes it to the edit driver.
async fn refuse_routed_create(
    host: &EngineHost,
    volume_id: Option<&VolumeId>,
    parent: &AppPath,
    name: &str,
) -> Option<MutationError> {
    // Joined the app path's way (#1491): on Windows `Path::join` put a `\` between a
    // POSIX volume's folder and the name (`/repo/.git\x`), one name the route gate
    // couldn't place. A name that's no plain name has no place to route: the name
    // check after this gate refuses it, typed.
    let name = AppName::from_listed_text(name).ok()?;
    let new_path = ListedFolder::new(parent).join(&name).ok()?;
    route_serving(host, volume_id.unwrap_or(root_volume_id_ref()), &new_path)
        .await
        .map(|routed| routed.mutation_refusal())
}

impl Operations {
    /// Creates a folder as a managed instant op and returns its new path.
    /// `parent` is read at the caller's edge (`from_wire`, tilde-expanded on the
    /// local disk), like every start's paths.
    ///
    /// Wraps `create_directory_core_on` in `manager::run_instant` (busy-marking the
    /// volume + registering a brief `Running` record) and emits the synthetic
    /// listing diff on success for local-FS-backed volumes.
    ///
    /// Test door: it mints its own operation id. The app names one up front
    /// through the `_as` twin, so its `StillRunning` reply can carry it.
    #[cfg(any(test, feature = "testing", feature = "golden"))]
    pub async fn create_directory_managed(
        &self,
        volume_id: Option<VolumeId>,
        parent: AppPathBuf,
        name: String,
        initiator: cmdr_operation_log::types::Initiator,
    ) -> Result<String, MutationError> {
        self.create_directory_managed_as(
            cmdr_operation_log::new_operation_id(),
            volume_id,
            parent,
            name,
            initiator,
        )
        .await
        .map(CreateOutcome::into_text)
    }

    /// [`Self::create_directory_managed`] as the operation `operation_id`: the
    /// command layer names it up front, so a `StillRunning` reply can say which
    /// queue operation the create is (`mutation_reply.rs`). A create routed into
    /// an archive runs as its own managed op under an id of its own.
    pub async fn create_directory_managed_as(
        &self,
        operation_id: OperationId,
        volume_id: Option<VolumeId>,
        parent: AppPathBuf,
        name: String,
        initiator: cmdr_operation_log::types::Initiator,
    ) -> Result<CreateOutcome, MutationError> {
        // Wrapped, not emitted per branch: the archive route is an early return and
        // the instant path has three `?`s after it, so any in-body emit would count a
        // biased subset. See `rename_managed`, which is wrapped for the same reason.
        let (result, target) =
            create_directory_managed_inner(self, operation_id, volume_id, parent, name, initiator).await;
        let fact = InstantMutationFact::of(InstantOp::CreateFolder, initiator, target, &result);
        self.host().events().instant_mutation_settled(fact);
        result
    }

    /// Creates an empty file as a managed instant op and returns its new path.
    /// Same shape as [`Self::create_directory_managed`], a test door too.
    #[cfg(any(test, feature = "testing", feature = "golden"))]
    pub async fn create_file_managed(
        &self,
        volume_id: Option<VolumeId>,
        parent: AppPathBuf,
        name: String,
        initiator: cmdr_operation_log::types::Initiator,
    ) -> Result<String, MutationError> {
        self.create_file_managed_as(
            cmdr_operation_log::new_operation_id(),
            volume_id,
            parent,
            name,
            initiator,
        )
        .await
        .map(CreateOutcome::into_text)
    }

    /// [`Self::create_file_managed`] as the operation `operation_id`; see
    /// [`Self::create_directory_managed_as`].
    pub async fn create_file_managed_as(
        &self,
        operation_id: OperationId,
        volume_id: Option<VolumeId>,
        parent: AppPathBuf,
        name: String,
        initiator: cmdr_operation_log::types::Initiator,
    ) -> Result<CreateOutcome, MutationError> {
        // Wrapped, not emitted per branch: the archive route is an early return and
        // the instant path has three `?`s after it, so any in-body emit would count a
        // biased subset. See `rename_managed`, which is wrapped for the same reason.
        let (result, target) = create_file_managed_inner(self, operation_id, volume_id, parent, name, initiator).await;
        let fact = InstantMutationFact::of(InstantOp::CreateFile, initiator, target, &result);
        self.host().events().instant_mutation_settled(fact);
        result
    }
}

/// The create itself. Returns where the new entry landed alongside its result, so
/// the wrapper above can label the event without re-deriving the route.
async fn create_directory_managed_inner(
    engine: &Operations,
    operation_id: OperationId,
    volume_id: Option<VolumeId>,
    parent: AppPathBuf,
    name: String,
    initiator: cmdr_operation_log::types::Initiator,
) -> (Result<CreateOutcome, MutationError>, InstantTarget) {
    // At the root its share answers at now (`serving_root.rs`).
    let parent = match volume_id.as_ref() {
        Some(volume_id) => engine.serving_root(volume_id).await.place(parent),
        None => parent,
    };
    // A parent that crosses into a `.zip` means the new folder lands INSIDE the
    // archive: route to the managed archive-edit driver (an O(archive) rewrite
    // with a real progress bar), not the instant path. Returns the operation id
    // (the FE queue window shows it), not a filesystem path. Parent-aware detection
    // (not the `std::fs`-only sync predicate) so creating inside a REMOTE zip
    // (direct SMB / MTP) routes too.
    if parent_crosses_archive_boundary(engine.host(), volume_id.as_ref(), &parent).await {
        return (
            route_archive_create(engine, &parent, &name, ArchiveEntryKind::Dir, volume_id, initiator)
                .await
                .map(CreateOutcome::ArchiveEditStarted),
            InstantTarget::Archive,
        );
    }
    if let Some(refusal) = refuse_routed_create(engine.host(), volume_id.as_ref(), &parent, &name).await {
        return (Err(refusal), InstantTarget::Volume);
    }

    let volume_id_for_diff = volume_id.clone();
    // Journal under the REAL volume id (`"root"` for the local drive) — the
    // volume-aware open/finalize collapse to the local shape when the id is root.
    let journal_volume_id = volume_id.as_ref().unwrap_or(root_volume_id_ref()).clone();
    let descriptor = instant_descriptor(
        engine.host(),
        operation_id,
        WriteOperationType::CreateFolder,
        volume_id.as_ref(),
        &name,
    );
    let op_id = descriptor.operation_id.clone();
    // The op's own scope on the engine, which journals it: an instant op has no
    // state to carry one.
    let scope = engine.op_scope();
    super::journal::open_volume_op(
        &scope,
        &op_id,
        cmdr_operation_log::types::OpKind::CreateFolder,
        initiator,
        &journal_volume_id,
        None,
        1,
    );

    // The op's own state, which a share that drops under the create waits with,
    // and where it says so.
    let state = engine.instant_state();
    let events = engine.host().operation_sink();
    let announce = instant_announce(events.as_deref(), &op_id, WriteOperationType::CreateFolder);
    let wait = InstantWait {
        state: &state,
        announce: announce.as_ref(),
    };
    // Journaled inside the instant op, so the queue never drops an operation the
    // history still calls running (`DETAILS.md` § "Managed instant ops").
    let create = async {
        let result = create_entry_core_on(
            engine.host(),
            volume_id,
            &parent,
            &name,
            CreatedKind::Folder,
            Some(&wait),
        )
        .await;
        state.endings.mutation_failed(result.as_ref().err());
        super::journal::journal_instant_create(
            &scope,
            cmdr_operation_log::types::OpKind::CreateFolder,
            cmdr_operation_log::types::EntryType::Dir,
            &journal_volume_id,
            result.as_ref().ok().map(|created| &*created.app),
            &state.endings,
        );
        result
    };
    let result = engine
        .manager()
        .run_instant(descriptor, Arc::clone(&state), create)
        .await;
    let created = match result {
        Ok(created) => created,
        // A create that never landed is still a create the user asked for, so it
        // leaves through the same exit and the wrapper labels it `failed`.
        Err(e) => return (Err(e), InstantTarget::Volume),
    };

    // Synthetic diff only works for volumes backed by the local filesystem.
    // Protocol-only volumes (MTP) handle UI updates through their own event systems.
    if should_emit_synthetic_diff(engine.host(), volume_id_for_diff.as_ref()) {
        created.patch_listings(engine.host(), volume_id_for_diff.as_ref());
    }
    (
        Ok(CreateOutcome::Created(created.placed.wire().into_owned())),
        InstantTarget::Volume,
    )
}

/// The create itself. Returns where the new entry landed alongside its result, so
/// the wrapper above can label the event without re-deriving the route.
async fn create_file_managed_inner(
    engine: &Operations,
    operation_id: OperationId,
    volume_id: Option<VolumeId>,
    parent: AppPathBuf,
    name: String,
    initiator: cmdr_operation_log::types::Initiator,
) -> (Result<CreateOutcome, MutationError>, InstantTarget) {
    // At the root its share answers at now (`serving_root.rs`).
    let parent = match volume_id.as_ref() {
        Some(volume_id) => engine.serving_root(volume_id).await.place(parent),
        None => parent,
    };
    // See `create_directory_managed`: a `.zip`-crossing parent routes the new
    // (empty) file into the archive via the managed edit driver (parent-aware, so
    // a REMOTE zip routes too).
    if parent_crosses_archive_boundary(engine.host(), volume_id.as_ref(), &parent).await {
        return (
            route_archive_create(engine, &parent, &name, ArchiveEntryKind::File, volume_id, initiator)
                .await
                .map(CreateOutcome::ArchiveEditStarted),
            InstantTarget::Archive,
        );
    }
    if let Some(refusal) = refuse_routed_create(engine.host(), volume_id.as_ref(), &parent, &name).await {
        return (Err(refusal), InstantTarget::Volume);
    }

    let volume_id_for_diff = volume_id.clone();
    let journal_volume_id = volume_id.as_ref().unwrap_or(root_volume_id_ref()).clone();
    let descriptor = instant_descriptor(
        engine.host(),
        operation_id,
        WriteOperationType::CreateFile,
        volume_id.as_ref(),
        &name,
    );
    let op_id = descriptor.operation_id.clone();
    // The op's own scope on the engine, which journals it: an instant op has no
    // state to carry one.
    let scope = engine.op_scope();
    super::journal::open_volume_op(
        &scope,
        &op_id,
        cmdr_operation_log::types::OpKind::CreateFile,
        initiator,
        &journal_volume_id,
        None,
        1,
    );

    // The op's own state, which a share that drops under the create waits with,
    // and where it says so.
    let state = engine.instant_state();
    let events = engine.host().operation_sink();
    let announce = instant_announce(events.as_deref(), &op_id, WriteOperationType::CreateFile);
    let wait = InstantWait {
        state: &state,
        announce: announce.as_ref(),
    };
    // Journaled inside the instant op, so the queue never drops an operation the
    // history still calls running (`DETAILS.md` § "Managed instant ops").
    let create = async {
        let result = create_entry_core_on(
            engine.host(),
            volume_id,
            &parent,
            &name,
            CreatedKind::EmptyFile,
            Some(&wait),
        )
        .await;
        state.endings.mutation_failed(result.as_ref().err());
        super::journal::journal_instant_create(
            &scope,
            cmdr_operation_log::types::OpKind::CreateFile,
            cmdr_operation_log::types::EntryType::File,
            &journal_volume_id,
            result.as_ref().ok().map(|created| &*created.app),
            &state.endings,
        );
        result
    };
    let result = engine
        .manager()
        .run_instant(descriptor, Arc::clone(&state), create)
        .await;
    let created = match result {
        Ok(created) => created,
        Err(e) => return (Err(e), InstantTarget::Volume),
    };

    if should_emit_synthetic_diff(engine.host(), volume_id_for_diff.as_ref()) {
        created.patch_listings(engine.host(), volume_id_for_diff.as_ref());
    }
    (
        Ok(CreateOutcome::Created(created.placed.wire().into_owned())),
        InstantTarget::Volume,
    )
}

/// Routes an in-archive mkdir/mkfile to the managed archive-edit driver. Builds
/// a one-entry changeset (an explicit directory entry, or a zero-byte file),
/// starts the managed op, and returns its operation id.
///
/// Note the return-value shift versus the instant path: this yields the
/// OPERATION ID, not the new filesystem path (an archive-inner path isn't a real
/// FS path, and the edit is asynchronous). The FE distinguishes archive-target
/// creates and reads the id as an operation handle, not a cursor target.
async fn route_archive_create(
    engine: &Operations,
    parent: &AppPath,
    name: &str,
    kind: ArchiveEntryKind,
    volume_id: Option<VolumeId>,
    initiator: cmdr_operation_log::types::Initiator,
) -> Result<String, MutationError> {
    // Confirmation happened at the routing site (parent-aware
    // `path_crosses_archive_boundary`), so a pure string split suffices — and it
    // works for a REMOTE zip, where the `std::fs` confirm would wrongly fail.
    let (archive_path, inner_parent) =
        archive_edit::archive_and_inner(parent).ok_or(MutationError::ArchiveNotEditable)?;
    // Only zip archives are writable; tar and 7z are browse + extract only.
    let parent_volume_id = volume_id.as_ref().unwrap_or(root_volume_id_ref());
    archive_edit::ensure_archive_writable(
        engine.host(),
        parent_volume_id,
        &archive_path,
        ReadOnlySide::Destination,
    )
    .await
    .map_err(|_| MutationError::ArchiveReadOnly)?;
    // An entry name is text, so a parent folder whose name isn't names no folder of the zip.
    let inner_path = archive_edit::join_inner_path(&inner_parent, name).ok_or_else(|| MutationError::NotFound {
        path: parent.wire().into_owned(),
    })?;

    // Reject a duplicate up front with the same friendly message the real-FS
    // mkdir/mkfile paths use, so the FE shows the standard "already exists" copy
    // instead of the raw `zip` "Duplicate filename" the mutator would hit at
    // write time — and no temp is built for a doomed edit.
    if archive_edit::archive_inner_exists(engine.host(), parent_volume_id, &archive_path, &inner_path).await {
        return Err(MutationError::AlreadyExists { name: name.to_string() });
    }

    let changeset = match kind {
        ArchiveEntryKind::Dir => Changeset {
            mkdirs: vec![inner_path],
            ..Default::default()
        },
        ArchiveEntryKind::File => Changeset {
            adds: vec![AddEntry {
                inner_path,
                source: AddSource::Bytes(Vec::new()),
            }],
            ..Default::default()
        },
    };

    let events = engine
        .host()
        .operation_sink()
        .ok_or(MutationError::ArchiveEditNotReady)?;
    let parent = engine.host().volumes().get(parent_volume_id);
    let items = super::summary::zip_entry_items(
        parent.as_deref(),
        &archive_path,
        [name].into_iter(),
        match kind {
            ArchiveEntryKind::Dir => WriteOperationType::CreateFolder,
            ArchiveEntryKind::File => WriteOperationType::CreateFile,
        },
    );
    let request = ArchiveEditRequest {
        archive_path,
        parent_volume_id: volume_id.unwrap_or_else(root_volume_id),
        changeset,
        summary: OperationSummaryText {
            source: Some(name.to_string()),
            destination: None,
            items: Some(items),
        },
        // No scan preview: nothing walked a tree to plan this edit.
        preview_id: None,
        packed_by: None,
        initiator,
    };
    let started =
        engine
            .archive_edit_start(events, request, 200)
            .await
            .map_err(|e| MutationError::ArchiveEditCouldntStart {
                detail: cmdr_fs::error_detail::ErrorDetail::of(e),
            })?;
    Ok(started.operation_id)
}

/// Builds the instant-op descriptor: no lanes, the new entry's name as the
/// summary, and the volume marked busy unless it's the local disk (never
/// ejectable, so it stays out of the busy set — no eject-menu churn for local
/// creates). No id means the local disk's.
///
/// `pub(super)` so the sibling numbered create (`create_numbered.rs`) routes through the same
/// managed `CreateFile` instant op (and journals for free).
pub(super) fn instant_descriptor(
    host: &EngineHost,
    operation_id: OperationId,
    op_type: WriteOperationType,
    volume_id: Option<&VolumeId>,
    name: &str,
) -> OperationDescriptor {
    let id = volume_id.unwrap_or(root_volume_id_ref());
    let volume_ids = if host.volumes().local_disk(id).is_some() {
        vec![]
    } else {
        vec![id.clone()]
    };
    OperationDescriptor {
        operation_id,
        operation_type: op_type,
        lanes: vec![],
        volume_ids,
        summary: OperationSummaryText {
            source: Some(name.to_string()),
            destination: None,
            items: None,
        },
        footprint: crate::manager::Footprint::nothing(),
        // An instant metadata op has no partial state, and no cancel path that
        // could catch it mid-flight.
        rollback_support: crate::types::RollbackSupport::InstantChange,
        // No scan preview: nothing walked a tree to plan this op.
        preview_id: None,
        reverses: None,
    }
}

/// The checks a new folder or file passes before anything touches a volume, shared by
/// `create_directory_core_on` and `create_file_core_on`: a name at all, a parent outside any
/// archive, and a name the destination's filesystem takes. Answers the volume id (`root` when
/// none was named).
///
/// The archive refusal is a defensive fallback: the managed wrappers route an archive-crossing
/// parent to `route_archive_create` BEFORE reaching core, so in production it never fires. It
/// guards a direct `*_core` caller (tests): core's plain-FS create can't reach inside a `.zip`,
/// so it refuses rather than attempting a bogus filesystem write. It asks `path_crosses` (NOT
/// `path_is_inside`) so a `.zip` file AS the parent (a child at the archive root) is caught too.
async fn refuse_unless_creatable(
    host: &EngineHost,
    volume_id: Option<VolumeId>,
    parent: &AppPath,
    name: &str,
) -> Result<VolumeId, MutationError> {
    if name.is_empty() {
        return Err(MutationError::NameEmpty);
    }
    // The `std::fs` predicate reads the local disk, so it asks the folder's native
    // spelling: a remote volume's `/docs` on Windows has none (where `Path` read it as
    // the current drive's root), and the browser build has no disk at all.
    // Split by the app path first: the predicate splits at `/`, and a Windows native path
    // has none.
    if archive_edit::archive_and_inner(parent)
        .and_then(|(archive, _inner)| archive.native_if_any())
        .is_some_and(|archive| cmdr_archive::path_crosses_archive_boundary(&archive))
    {
        return Err(MutationError::ArchiveNotEditable);
    }
    let volume_id = volume_id.unwrap_or_else(root_volume_id);
    crate::name_rules::check_new_name(host, &volume_id, parent, name).await?;
    Ok(volume_id.clone())
}

/// Core mkdir logic: validates the name, resolves the volume, registers the
/// downloads-watcher ignore, and issues the `create_directory` syscall. Returns
/// the new entry's path. Kept separate from the managed wrapper so it's testable
/// without the operation manager, against `host`'s volumes and own-write seam.
/// `parent` must already be tilde-expanded by the caller. The managed wrapper runs
/// the shared body (`create_entry_core_on`) itself, so this door is the tests'.
#[cfg(any(test, feature = "testing"))]
pub async fn create_directory_core_on(
    host: &EngineHost,
    volume_id: Option<VolumeId>,
    parent: &AppPath,
    name: &str,
) -> Result<PathBuf, MutationError> {
    create_entry_core_on(host, volume_id, parent, name, CreatedKind::Folder, None)
        .await
        .map(|created| crate::testing::start_native_of(&created.placed))
}

/// A new entry where it landed: the place the create resolved (`placed`, which the downloads
/// watcher hears, the pane patch lands, and the reply names), and the app path the person
/// asked for, which the volume call and the journal take (split by the app path, so a POSIX
/// server's `a\b` is one name on Windows too, #1381).
pub(crate) struct CreatedEntry {
    pub(crate) placed: AppPathBuf,
    pub(crate) app: AppPathBuf,
}

impl CreatedEntry {
    /// Lands the new entry in the panes on its own volume (`patch_listings_after_create`),
    /// under its own folder. Only a local-FS volume patches (`should_emit_synthetic_diff`), at
    /// the native spelling its stat takes (`wire_paths::start_native`).
    fn patch_listings(&self, host: &EngineHost, volume_id: Option<&VolumeId>) {
        let Ok(native) = crate::wire_paths::start_native(&self.placed) else {
            return;
        };
        if let Some(parent) = native.parent() {
            patch_listings_after_create(host, volume_id, &native, parent);
        }
    }
}

/// The one body behind `create_directory_core_on` and `create_file_core_on`, which differ only
/// in the volume call that makes the entry.
///
/// `outage_wait` is the managed op's state and where it announces a wait: a share that drops
/// under the create is waited for and the create settled (`instant_outage.rs`). `None` for the
/// test doors, which own no engine to wait with: a drop fails the create at once.
async fn create_entry_core_on(
    host: &EngineHost,
    volume_id: Option<VolumeId>,
    parent: &AppPath,
    name: &str,
    kind: CreatedKind,
    outage_wait: Option<&InstantWait<'_>>,
) -> Result<CreatedEntry, MutationError> {
    let volume_id = refuse_unless_creatable(host, volume_id, parent, name).await?;

    // Try to use Volume abstraction. Plain `get`: the archive gates above sent an
    // in-zip parent to the archive-edit driver.
    if let Some(volume) = host.volumes().get(&volume_id) {
        let CreatedEntry {
            placed,
            app: new_path_app,
        } = new_entry_path(host, volume.as_ref(), &volume_id, parent, name).await?;

        // Register the new path with the downloads watcher's ignore set; no-ops for paths
        // outside ~/Downloads, and for a volume with no local twin.
        let _announced = host.announce_app_on(volume.as_ref(), &placed);

        let created = match outage_wait {
            Some(wait) => {
                super::instant_outage::create_riding_out_drops(wait.state, wait.announce, &volume, &new_path_app, kind)
                    .await
            }
            None => kind.make(volume.as_ref(), &new_path_app).await,
        };
        created.map_err(|e| named_conflict_or_volume(e, name))?;

        return Ok(CreatedEntry {
            placed,
            app: new_path_app,
        });
    }

    // "root" and every mounted volume is always registered in `VolumeManager`,
    // so reaching here means a phone or saved server nobody connected yet, or a
    // volume unregistered out from under us (an unmount race). Error out instead
    // of falling back to an untimed synchronous `std::fs::create_dir` or
    // `File::create_new` on the async executor, which would violate this module's
    // "every FS-touching command is timed" contract on a hung mount.
    Err(super::mutation_error::unregistered_volume_refusal(
        host.volumes(),
        volume_id,
        crate::transfer::volume::failed_path_text(parent),
    )
    .await)
}

/// Where the new folder or file `name` goes in `parent`: spelled the way the
/// volume wants new names, and refused as taken when the folder already holds
/// the name under another Unicode spelling, which a byte-exact share would
/// otherwise create a twin beside (`look_alike.rs`). A pane showing `parent`
/// answers that from its listing, so the person isn't waiting on a re-read.
async fn new_entry_path(
    host: &EngineHost,
    volume: &dyn Volume,
    volume_id: &VolumeId,
    parent: &AppPath,
    name: &str,
) -> Result<CreatedEntry, MutationError> {
    // Joined typed: on Windows `Path::join` would make `/docs` + `photos` the one name
    // `docs\photos` in `/` of a POSIX volume. The name is what a person typed, spelled the
    // way the volume wants new names, then read literally in its alphabet (`typed_child`):
    // a pasted escape-range character lands as itself. ❗ The answer is that typed path,
    // ❌ never `place_new_entry`'s place re-read as text: a round trip through the native
    // text reads the decoded character as a live escape, another byte.
    let asked = crate::wire_paths::typed_child(parent, &volume.spell_new_name(name), volume.namer())
        .map_err(|reason| MutationError::NameNotAllowed { reason })?;
    // A file no lookup reaches holds the name (`twin_names.rs`): the create would find it free.
    refuse_unreachable_look_alike(host, volume, &asked, &[]).await?;
    match place_new_entry(host.listings(), volume, volume_id, &asked, None).await {
        // The name is spelled already.
        Ok(NewEntry::Free(placed)) => Ok(CreatedEntry { placed, app: asked }),
        Ok(NewEntry::Taken(_) | NewEntry::Ambiguous) => Err(MutationError::AlreadyExists { name: name.to_string() }),
        Err(error) => Err(MutationError::Volume { error }),
    }
}

/// Reports a taken name by the NAME the user typed, and everything else by the
/// volume's own typed answer.
///
/// The name matters because the New Folder / New File dialog quotes it back
/// inline, right under the field the user is still standing in; the volume's
/// `AlreadyExists` carries the full path, which reads as a different thing
/// entirely in a one-line inline message.
fn named_conflict_or_volume(e: cmdr_fs::volume::VolumeError, name: &str) -> MutationError {
    match e {
        cmdr_fs::volume::VolumeError::AlreadyExists(_) => MutationError::AlreadyExists { name: name.to_string() },
        other => MutationError::Volume { error: other },
    }
}

/// Core file-creation logic, against `host`'s volumes and own-write seam. Same
/// shape as [`create_directory_core_on`].
#[cfg(test)]
pub(crate) async fn create_file_core_on(
    host: &EngineHost,
    volume_id: Option<VolumeId>,
    parent: &AppPath,
    name: &str,
) -> Result<PathBuf, MutationError> {
    create_entry_core_on(host, volume_id, parent, name, CreatedKind::EmptyFile, None)
        .await
        .map(|created| crate::testing::start_native_of(&created.placed))
}

/// Returns true if a synthetic entry diff should be emitted for this volume.
/// Protocol-only volumes (like MTP) don't support `std::fs` access, so synthetic
/// diffs would fail. These volumes handle UI updates through their own event systems.
///
/// `pub(super)` so the sibling numbered create (`create_numbered.rs`) reuses the same
/// listing-cache update the create op emits (cursor-land parity with mkfile).
pub(super) fn should_emit_synthetic_diff(host: &EngineHost, volume_id: Option<&VolumeId>) -> bool {
    match volume_id {
        None => true, // No volume_id means local filesystem
        Some(id) => host.volumes().get(id).is_none_or(|v| v.supports_local_fs_access()),
    }
}

/// Lands a newly created entry in the panes on its own volume, the way every
/// other local mutation does: the local backend's mutation patch stats it and
/// hands an `Added` to the composer (index, badges, then panes). A pane that
/// already holds the path (the watcher got there first) gets the fresher stat as
/// an upsert, tags carried forward.
///
/// `new_path`'s own filename, never the name the user typed: the paste retry
/// loop may have picked `pasted (N)`. `None` is the local filesystem (`root`);
/// this only runs for local-FS volumes (`should_emit_synthetic_diff`).
///
/// `pub(super)` so the sibling numbered create (`create_numbered.rs`) reuses it (see
/// `should_emit_synthetic_diff`).
pub(super) fn patch_listings_after_create(
    host: &EngineHost,
    volume_id: Option<&VolumeId>,
    new_path: &Path,
    parent_path: &Path,
) {
    let Some(name) = new_path.file_name() else {
        log::warn!("Created entry has no filename: {}", LogPrivate::path(new_path));
        return;
    };
    crate::local_disk::patch_listings_after(
        host.listings(),
        volume_id.unwrap_or(root_volume_id_ref()),
        parent_path,
        MutationEvent::Created(name.to_string_lossy().into_owned()),
    );
}

#[cfg(test)]
mod tests;
