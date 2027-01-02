//! `create_folder` and `create_file`: one new, empty entry in a folder, by path.
//!
//! An instant managed op: the engine's own create (`create_directory_managed_as` and its file
//! twin) runs the check, the write, the journal row, and the listing patch, credited to the call's
//! initiator. A name the volume refuses comes back as the engine's typed `MutationError`, which
//! maps here onto a typed refusal; ❌ no name check lives in this crate, so the words of "what's a
//! name" stay one rule, the volume's.
//!
//! A parent inside a zip is the engine's archive edit, an operation of its own: the answer says
//! `started` and names that operation (`operation_status` follows it), and the engine says up
//! front that it's not rollbackable (`zipEditUnsupported`).

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::validation::ValidationError;
use cmdr_fs::volume::{VolumeError, VolumeId};
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{ConflictResolution, CreateOutcome, MutationError, Operations, PlannedWrite, Reversibility};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::intent::{ReversibilityView, plan};
use super::place::{PlacedMiss, Side, app_path, place, volume_facts, volume_id_of};
use crate::ctx::{CallCtx, ToolAnswer, ToolFailure, WriteIntent};
use crate::host::{Credited, Host, WriteTargetRefusal};
use crate::json::{self, decode_request, failure_for, wire};
use crate::path_fields::WriteTargetText;
use crate::place::{Location, LocationInput};
use crate::tool::{Failure, Tool, WireRefusal};

/// `create_folder`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateFolderRequest {
    /// The folder to create the new folder in: an absolute or ~-relative path.
    pub(crate) parent: WriteTargetText,
    /// From list_volumes or a result's location; omit for a path on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// The new folder's name: one name, not a path.
    pub(crate) name: String,
    /// true answers where the folder would land and whether undo could reverse it, and creates
    /// nothing.
    pub(crate) dry_run: Option<bool>,
}

/// `create_file`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateFileRequest {
    /// The folder to create the new file in: an absolute or ~-relative path.
    pub(crate) parent: WriteTargetText,
    /// From list_volumes or a result's location; omit for a path on a connected volume.
    pub(crate) volume_id: Option<String>,
    /// The new file's name: one name, not a path. The file starts empty.
    pub(crate) name: String,
    /// true answers where the file would land and whether undo could reverse it, and creates
    /// nothing.
    pub(crate) dry_run: Option<bool>,
}

/// Which entry a create makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewEntry {
    Folder,
    File,
}

impl NewEntry {
    fn planned(self) -> PlannedWrite {
        match self {
            Self::Folder => PlannedWrite::CreateFolder,
            Self::File => PlannedWrite::CreateFile,
        }
    }

    fn token(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::File => "file",
        }
    }
}

/// What a create refuses: the engine's typed refusal, as tokens a model branches on.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum CreateRefusal {
    /// The name is blank, or only whitespace.
    NameEmpty,
    /// The volume doesn't take the name: a `/`, a null byte, or a rule of its own (a reserved
    /// name on a share, a `:` on an exFAT stick). `reason` says which.
    NameNotAllowed { reason: ValidationError },
    /// Something already holds that name (under another Unicode spelling too).
    AlreadyExists { name: String },
    /// The parent isn't there any more.
    ParentNotFound { path: String },
    /// The parent refuses writes.
    ParentNotWritable { path: String },
    /// macOS's user-immutable flag ("Locked" in Get Info) is set.
    FileLocked { path: String },
    /// System Integrity Protection owns the path; no permission grant unlocks it.
    SipProtected { path: String },
    /// The place is read-only: a read-only volume, a repository's `.git` view, an archive that
    /// can't be edited (only zip can).
    ReadOnly { path: String },
    /// The place takes no new entry from an agent: credentials, Cmdr's own data (a folder named
    /// `MEMORY.md` would jam the agent's memory), or an autostart place (a launch agent, a shell's
    /// startup file, a repository's hooks), where an entry runs later. `kind` names which.
    WriteProtected { kind: WriteTargetRefusal },
    /// Nothing proves where the place is (a hung mount, a path with no native spelling), so the
    /// write fails closed.
    WriteTargetUnchecked,
    /// The volume is full.
    StorageFull,
    /// The volume went away or didn't answer: a share that dropped, a phone unplugged.
    VolumeUnreachable { volume_id: VolumeId },
}

impl WireRefusal for CreateRefusal {
    fn message(&self) -> String {
        match self {
            Self::NameEmpty => "The name is empty. Send a name with at least one visible character.".into(),
            Self::NameNotAllowed { .. } => {
                "This volume doesn't take that name. `reason` says which rule it breaks; send one name, not a path."
                    .into()
            }
            Self::AlreadyExists { name } => {
                format!("Something named '{name}' already exists there. Nothing was created; pick another name.")
            }
            Self::ParentNotFound { path } => format!("The folder {path} isn't there. Nothing was created."),
            Self::ParentNotWritable { path } => format!("{path} doesn't allow new entries. Nothing was created."),
            Self::FileLocked { path } => format!("{path} is locked, so nothing can be added to it."),
            Self::SipProtected { path } => format!("macOS protects {path}, so nothing can be added to it."),
            Self::ReadOnly { path } => format!("{path} is read-only. Nothing was created."),
            Self::WriteProtected { .. } => "Cmdr keeps agents from creating things there: credentials, Cmdr's own data, and places a program starts from by itself are the user's to change. Nothing was created; `kind` says which. Tell the user.".into(),
            Self::WriteTargetUnchecked => "Cmdr couldn't prove where that place is, so it refused to create anything there. Check that the volume answers, then retry.".into(),
            Self::StorageFull => "The volume is full. Nothing was created.".into(),
            Self::VolumeUnreachable { volume_id } => format!(
                "The volume {volume_id} isn't answering. Nothing was created; check list_volumes, or tell the user it needs connecting."
            ),
        }
    }

    fn every_variant() -> Vec<Self> {
        vec![
            Self::NameEmpty,
            Self::NameNotAllowed {
                reason: ValidationError::Empty,
            },
            Self::AlreadyExists { name: String::new() },
            Self::ParentNotFound { path: String::new() },
            Self::ParentNotWritable { path: String::new() },
            Self::FileLocked { path: String::new() },
            Self::SipProtected { path: String::new() },
            Self::ReadOnly { path: String::new() },
            Self::WriteProtected {
                kind: WriteTargetRefusal::Autostart,
            },
            Self::WriteTargetUnchecked,
            Self::StorageFull,
            Self::VolumeUnreachable {
                volume_id: VolumeId::from_wire(String::new()),
            },
        ]
    }
}

/// What a create did.
pub(crate) enum CreateAnswer {
    /// The entry exists now.
    Created {
        kind: NewEntry,
        location: Location,
        operation_id: OperationId,
        reversibility: Reversibility,
    },
    /// The parent is inside a zip: the edit runs as its own operation, which isn't over yet.
    Started {
        kind: NewEntry,
        parent: Location,
        name: String,
        operation_id: OperationId,
        reversibility: Reversibility,
    },
    /// `dryRun`: the plan, and nothing else happened.
    DryRun {
        kind: NewEntry,
        name: String,
        intent: Box<WriteIntent>,
    },
    /// The parent couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// The words after an archive create starts.
const STARTED_NOTE: &str = "The new entry is inside a zip, so Cmdr rewrites the archive as an operation of its own. It isn't done yet: follow operationId with operation_status, and expect no undo for it.";

/// A create's wire answer.
fn shape(answer: CreateAnswer) -> Value {
    match answer {
        CreateAnswer::Miss(miss) => wire(&*miss),
        CreateAnswer::Created {
            kind,
            location,
            operation_id,
            reversibility,
        } => wire(&serde_json::json!({
            "created": kind.token(),
            "location": location,
            "operationId": operation_id.as_str(),
            "reversibility": ReversibilityView::from(reversibility),
        })),
        CreateAnswer::Started {
            kind,
            parent,
            name,
            operation_id,
            reversibility,
        } => wire(&serde_json::json!({
            "started": kind.token(),
            "in": parent,
            "name": name,
            "operationId": operation_id.as_str(),
            "reversibility": ReversibilityView::from(reversibility),
            "note": STARTED_NOTE,
        })),
        CreateAnswer::DryRun { kind, name, intent } => wire(&serde_json::json!({
            "dryRun": true,
            "wouldCreate": kind.token(),
            "in": intent.destination,
            "name": name,
            // The volume checks a name when it creates (its rules, a taken spelling): a dry run
            // doesn't touch the volume, so it can't say the name will be accepted.
            "nameChecked": false,
            "reversibility": ReversibilityView::from(intent.reversibility),
        })),
    }
}

/// The engine's typed refusal as ours. A create that ended in something nothing above names is
/// the host's break, with the engine's own text.
fn refusal(error: MutationError, parent: &Location) -> Failure<CreateRefusal> {
    let here = || parent.path.clone();
    match error {
        MutationError::NameEmpty => Failure::Tool(CreateRefusal::NameEmpty),
        MutationError::NameNotAllowed { reason } => Failure::Tool(CreateRefusal::NameNotAllowed { reason }),
        // Out of reach is taken all the same, and another name is the one way on for an agent.
        MutationError::AlreadyExists { name } | MutationError::NameOutOfReach { name } => {
            Failure::Tool(CreateRefusal::AlreadyExists { name })
        }
        MutationError::NotFound { path } => Failure::Tool(CreateRefusal::ParentNotFound { path }),
        MutationError::ParentNotWritable { path } => Failure::Tool(CreateRefusal::ParentNotWritable { path }),
        MutationError::FileLocked { path } => Failure::Tool(CreateRefusal::FileLocked { path }),
        MutationError::SipProtected { path } => Failure::Tool(CreateRefusal::SipProtected { path }),
        MutationError::ArchiveNotEditable | MutationError::ArchiveReadOnly => {
            Failure::Tool(CreateRefusal::ReadOnly { path: here() })
        }
        MutationError::VolumeGone { volume_id } => Failure::Tool(CreateRefusal::VolumeUnreachable {
            volume_id: volume_id.clone(),
        }),
        MutationError::Volume { error } => match error {
            // It names the new entry, and what's missing is the folder above it.
            VolumeError::NotFound(_) => Failure::Tool(CreateRefusal::ParentNotFound { path: here() }),
            VolumeError::ReadOnly(path) => Failure::Tool(CreateRefusal::ReadOnly { path }),
            VolumeError::PermissionDenied { path, .. } => Failure::Tool(CreateRefusal::ParentNotWritable { path }),
            VolumeError::StorageFull { .. } => Failure::Tool(CreateRefusal::StorageFull),
            VolumeError::NotConnected(_)
            | VolumeError::DeviceDisconnected(_)
            | VolumeError::DeviceSessionReset(_)
            | VolumeError::AnswerCutOff(_)
            | VolumeError::ConnectionTimeout(_) => Failure::Tool(CreateRefusal::VolumeUnreachable {
                volume_id: parent.volume_id.clone(),
            }),
            other => Failure::internal(MutationError::Volume { error: other }),
        },
        // `TimedOut` leaves the create possibly landed, and the rest (a panicked task, a driver
        // that wasn't ready) is the host's: nothing a caller's params could change.
        other => Failure::internal(other),
    }
}

/// Where a create would land and whether undo could reverse it, before anything is made.
enum Planned {
    /// The parent, placed, and the plan over it.
    Ready {
        parent: Location,
        parent_app: AppPathBuf,
        intent: Box<WriteIntent>,
    },
    /// The parent couldn't be placed.
    Miss(Box<PlacedMiss>),
}

/// Places the parent, asks the host's gate about the new entry's real place, and plans. Reads only.
async fn plan_one(
    host: &Host,
    kind: NewEntry,
    parent: String,
    volume_id: Option<VolumeId>,
    name: &str,
) -> Result<Planned, Failure<CreateRefusal>> {
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let facts = volume_facts(host).await?;
    let input = LocationInput {
        volume_id,
        path: parent,
    };
    let placed = match place(&facts, &input, Side::Destination) {
        Ok(placed) => placed,
        Err(miss) => return Ok(Planned::Miss(miss)),
    };
    let parent_place = placed.location;
    let parent_app = app_path(&parent_place.path, "parent")?;

    // The real place, parent joined with the name, in a dry run too: a dry run that said "fine"
    // for a place the real call refuses would mislead. A host with no gate can't vouch for any
    // place, so nothing is created.
    let gate = host.content_gate().ok_or(Failure::Unavailable("contentGate"))?;
    let target = format!("{}/{}", parent_place.path.trim_end_matches('/'), name);
    gate.write_target(&target).await.map_err(|refused| match refused {
        WriteTargetRefusal::Unchecked => Failure::Tool(CreateRefusal::WriteTargetUnchecked),
        kind => Failure::Tool(CreateRefusal::WriteProtected { kind }),
    })?;

    let intent = plan(
        engine,
        kind.planned(),
        parent_place.volume_id.clone(),
        Vec::new(),
        Vec::new(),
        Some(parent_place.clone()),
        ConflictResolution::Skip,
    )
    .await;
    Ok(Planned::Ready {
        parent: parent_place,
        parent_app,
        intent: Box::new(intent),
    })
}

/// The create both tools run: place the parent, plan, then (unless `dryRun`) call the engine.
async fn create(
    host: &Host,
    call: &CallCtx,
    kind: NewEntry,
    parent: String,
    volume_id: Option<VolumeId>,
    name: String,
    dry_run: bool,
) -> Result<CreateAnswer, Failure<CreateRefusal>> {
    let engine = host.engine().ok_or(Failure::Unavailable("engine"))?;
    let (parent_place, parent_app, intent) = match plan_one(host, kind, parent, volume_id, &name).await? {
        Planned::Ready {
            parent,
            parent_app,
            intent,
        } => (parent, parent_app, intent),
        Planned::Miss(miss) => return Ok(CreateAnswer::Miss(miss)),
    };
    if dry_run {
        return Ok(CreateAnswer::DryRun { kind, name, intent });
    }

    let operation_id = cmdr_operation_log::new_operation_id();
    let _credited = Credited::to(host, call, &operation_id);
    let made = run_engine(
        engine,
        kind,
        operation_id.clone(),
        parent_place.volume_id.clone(),
        parent_app,
        name.clone(),
        call,
    )
    .await
    .map_err(|error| refusal(error, &parent_place))?;
    Ok(match made {
        CreateOutcome::Created(path) => CreateAnswer::Created {
            kind,
            location: Location {
                volume_id: parent_place.volume_id,
                path,
            },
            operation_id,
            reversibility: intent.reversibility,
        },
        CreateOutcome::ArchiveEditStarted(edit_operation_id) => {
            let operation_id = Credited::started_as(host, call, edit_operation_id);
            CreateAnswer::Started {
                kind,
                parent: parent_place,
                name,
                operation_id,
                reversibility: intent.reversibility,
            }
        }
    })
}

/// The engine's managed create for `kind`, credited to the call's initiator.
async fn run_engine(
    engine: &Operations,
    kind: NewEntry,
    operation_id: OperationId,
    volume_id: VolumeId,
    parent: AppPathBuf,
    name: String,
    call: &CallCtx,
) -> Result<CreateOutcome, MutationError> {
    match kind {
        NewEntry::Folder => {
            engine
                .create_directory_managed_as(operation_id, Some(volume_id), parent, name, call.initiator)
                .await
        }
        NewEntry::File => {
            engine
                .create_file_managed_as(operation_id, Some(volume_id), parent, name, call.initiator)
                .await
        }
    }
}

/// The `create_folder` tool.
struct CreateFolderTool;

impl Tool for CreateFolderTool {
    type Request = CreateFolderRequest;
    type Answer = CreateAnswer;
    type Refusal = CreateRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: CreateFolderRequest,
    ) -> Result<CreateAnswer, Failure<CreateRefusal>> {
        create(
            host,
            call,
            NewEntry::Folder,
            request.parent.0,
            volume_id_of(request.volume_id),
            request.name,
            request.dry_run.unwrap_or(false),
        )
        .await
    }

    fn shape(answer: CreateAnswer, _budget: usize) -> Value {
        shape(answer)
    }
}

/// The `create_file` tool.
struct CreateFileTool;

impl Tool for CreateFileTool {
    type Request = CreateFileRequest;
    type Answer = CreateAnswer;
    type Refusal = CreateRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: CreateFileRequest,
    ) -> Result<CreateAnswer, Failure<CreateRefusal>> {
        create(
            host,
            call,
            NewEntry::File,
            request.parent.0,
            volume_id_of(request.volume_id),
            request.name,
            request.dry_run.unwrap_or(false),
        )
        .await
    }

    fn shape(answer: CreateAnswer, _budget: usize) -> Value {
        shape(answer)
    }
}

/// `create_folder`: a new, empty folder in a folder, by path.
pub async fn create_folder(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<CreateFolderTool>(host, ctx, params).await
}

/// `create_file`: a new, empty file in a folder, by path.
pub async fn create_file(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<CreateFileTool>(host, ctx, params).await
}

/// Plans `create_folder` (or, with `file`, `create_file`) from a call's params: see
/// [`plan_light_write`](super::plan_light_write).
pub(super) async fn plan_create(host: &Host, params: &Value, file: bool) -> Result<Option<WriteIntent>, ToolFailure> {
    let planned = if file {
        let request = decode_request::<CreateFileRequest>(params)?;
        plan_one(
            host,
            NewEntry::File,
            request.parent.0,
            volume_id_of(request.volume_id),
            &request.name,
        )
        .await
        .map_err(|failure| failure_for::<CreateFileRequest, _>(failure, params))?
    } else {
        let request = decode_request::<CreateFolderRequest>(params)?;
        plan_one(
            host,
            NewEntry::Folder,
            request.parent.0,
            volume_id_of(request.volume_id),
            &request.name,
        )
        .await
        .map_err(|failure| failure_for::<CreateFolderRequest, _>(failure, params))?
    };
    Ok(match planned {
        Planned::Ready { intent, .. } => Some(*intent),
        Planned::Miss(_) => None,
    })
}

#[cfg(test)]
mod tests;
