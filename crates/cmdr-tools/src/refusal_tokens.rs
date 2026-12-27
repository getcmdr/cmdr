//! Every refusal token the agent door speaks, once: [`ALL`] is the list, and each constant's doc is
//! the token's one meaning.
//!
//! A token means one thing across every door and every tool (`docs/specs/typed-core-plan.md`
//! § 1), and rides `data.refusal` alone: the app builds a refusal only through
//! `ToolError::refused(RefusalToken)`, and `ToolError::with_data` refuses a `refusal` or `reason`
//! key. The cells next to this file check that [`ALL`] is sorted and unique, that every token a
//! typed set produces is listed ([`super::policy::Refusal`], the path door's, the ask gate's, and the
//! crate's own typed tools'), and that nothing else writes the key.

/// One refusal token, as it rides the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct RefusalToken(&'static str);

impl RefusalToken {
    /// The token's wire spelling.
    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// The listed token spelled `wire`, for a token the window relayed (a round trip's answer, a
    /// dialog's refusal), or [`SOMETHING_ELSE`] when the window sent one this list doesn't know:
    /// an unknown spelling never reaches a model as a token that means nothing.
    pub(crate) fn from_wire(wire: &str) -> Self {
        ALL.iter()
            .copied()
            .find(|token| token.as_str() == wire)
            .unwrap_or_else(|| {
                // The spelling is the window's own, so a new one is a missing constant here: say so,
                // and keep the log to identifier-shaped text.
                let shaped = !wire.is_empty() && wire.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                log::warn!(
                    target: "cmdr_lib::tools::refusal_tokens",
                    "The window sent a refusal token the list doesn't know: {}",
                    if shaped { wire } else { "(not a token)" }
                );
                SOMETHING_ELSE
            })
    }
}

impl PartialEq<&str> for RefusalToken {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl std::fmt::Display for RefusalToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

/// `agentNotAllowed`: A person said "Don't allow" to this agent, so every call but `request_access` refuses until they change it in Cmdr.
pub(crate) const AGENT_NOT_ALLOWED: RefusalToken = RefusalToken("agentNotAllowed");

/// `contentsNotGranted`: The agent's grant doesn't include reading file contents.
pub(crate) const CONTENTS_NOT_GRANTED: RefusalToken = RefusalToken("contentsNotGranted");

/// `needsGrant`: The agent has no grant, so every call but `request_access` refuses; the refusal's facts say where its request stands.
pub(crate) const NEEDS_GRANT: RefusalToken = RefusalToken("needsGrant");

/// `outsideGrant`: A path the call names is outside the agent's grant (`field` and `path` as given say which).
pub(crate) const OUTSIDE_GRANT: RefusalToken = RefusalToken("outsideGrant");

/// `paneOutsideGrant`: The pane the call acts on, or where a navigating tool would take it, is outside the agent's grant.
pub(crate) const PANE_OUTSIDE_GRANT: RefusalToken = RefusalToken("paneOutsideGrant");

/// `paneUnknown`: Cmdr can't tell where the pane is right now (no window, no state, or the check ran out of time), so it can't say it's inside the grant.
pub(crate) const PANE_UNKNOWN: RefusalToken = RefusalToken("paneUnknown");

/// `socketOnly`: Only an outside agent connecting through `cmdr mcp` can do this.
pub(crate) const SOCKET_ONLY: RefusalToken = RefusalToken("socketOnly");

/// `unscopedTool`: The tool can't keep to a grant's folders yet, so it refuses every outside agent.
pub(crate) const UNSCOPED_TOOL: RefusalToken = RefusalToken("unscopedTool");

/// `askCmdrOnly`: Only Ask Cmdr runs the tool. An outside client normally hears that no such tool exists; this is the answer if one ever got past that.
pub(crate) const ASK_CMDR_ONLY: RefusalToken = RefusalToken("askCmdrOnly");

/// `aiOff`: The organization's policy turns AI off, so nobody in the app can change it.
pub(crate) const AI_OFF: RefusalToken = RefusalToken("aiOff");

/// `cloudAiOff`: The organization's policy turns cloud AI off, so nobody in the app can change it.
pub(crate) const CLOUD_AI_OFF: RefusalToken = RefusalToken("cloudAiOff");

/// `hostNotAllowed`: The organization's policy doesn't allow this AI provider's host.
pub(crate) const HOST_NOT_ALLOWED: RefusalToken = RefusalToken("hostNotAllowed");

/// `destination`: A dialog won't open because its destination can't take the write (the window's start gate); the message says why.
pub(crate) const DESTINATION: RefusalToken = RefusalToken("destination");

/// `destinationChanged` (from a transfer): The destination isn't the place it was when the write was planned (a link was swapped in, or the folder was replaced), so nothing was written; `path` names it.
pub(crate) const DESTINATION_CHANGED: RefusalToken = RefusalToken("destinationChanged");

/// `engineRefused` (from a transfer): The engine refused to start it; `error` is its typed reason.
pub(crate) const ENGINE_REFUSED: RefusalToken = RefusalToken("engineRefused");

/// `holdsCmdrData` (from a transfer): An item that would move holds Cmdr's own data under it, or a folder would merge into that data; no agent does either, whoever agrees. `side` and `path` say which.
pub(crate) const HOLDS_CMDR_DATA: RefusalToken = RefusalToken("holdsCmdrData");

/// `homeFolder`: A dialog won't open because the home folder is in the way (the window's home-folder guard).
pub(crate) const HOME_FOLDER: RefusalToken = RefusalToken("homeFolder");

/// `nothingOpened`: A dialog never opened: the pane has nothing to act on right now.
pub(crate) const NOTHING_OPENED: RefusalToken = RefusalToken("nothingOpened");

/// `queryRefused`: A `search` can't run the query as asked: an invalid pattern, or one that narrows nothing while ground still needs walking. The message says what to change.
pub(crate) const QUERY_REFUSED: RefusalToken = RefusalToken("queryRefused");

/// `paneMoved`: A direct create was checked against one folder, and the pane held another when the window made it, so nothing was created.
pub(crate) const PANE_MOVED: RefusalToken = RefusalToken("paneMoved");

/// `readOnly`: The place a write would land in is read-only: a dialog won't open (the window's start gate), or a create refuses (a read-only volume, a repository's `.git` view, an archive that can't be edited).
pub(crate) const READ_ONLY: RefusalToken = RefusalToken("readOnly");

/// `source`: A dialog won't open because a source can't be acted on (the window's start gate); the message says why.
pub(crate) const SOURCE: RefusalToken = RefusalToken("source");

/// `dialogOpen`: A dialog is open, so nothing new can start; `blockingDialog` names it.
pub(crate) const DIALOG_OPEN: RefusalToken = RefusalToken("dialogOpen");

/// `invalidSpec`: `multi_rename`'s rename settings don't run: the mask doesn't compile, or its media fields need more files read than one call may; `specError` holds the typed detail.
pub(crate) const INVALID_SPEC: RefusalToken = RefusalToken("invalidSpec");

/// `somethingElse`: The window refused with a token this list doesn't know.
pub(crate) const SOMETHING_ELSE: RefusalToken = RefusalToken("somethingElse");

/// `ambiguousVolumeName`: A volume name matches more than one volume; `matchingVolumeIds` lists them.
pub(crate) const AMBIGUOUS_VOLUME_NAME: RefusalToken = RefusalToken("ambiguousVolumeName");

/// `alreadyEditing`: A rename editor is already open on the item.
pub(crate) const ALREADY_EDITING: RefusalToken = RefusalToken("alreadyEditing");

/// `alreadyRolledBack`: The operation was fully reversed already, so there's nothing to undo.
pub(crate) const ALREADY_ROLLED_BACK: RefusalToken = RefusalToken("alreadyRolledBack");

/// `alreadyRollingBack`: The operation is being rolled back right now.
pub(crate) const ALREADY_ROLLING_BACK: RefusalToken = RefusalToken("alreadyRollingBack");

/// `ambiguousName`: A name fits more than one item (several search results share it, or it's shown with U+FFFD placeholders), so it can't say which is meant.
pub(crate) const AMBIGUOUS_NAME: RefusalToken = RefusalToken("ambiguousName");

/// `busy`: An eject was refused because the volume is in use.
pub(crate) const BUSY: RefusalToken = RefusalToken("busy");

/// `badDate`: A `search` date param isn't an ISO date (`YYYY-MM-DD`) on or after 1970-01-01 (`field` and `got` say which); the message says why.
pub(crate) const BAD_DATE: RefusalToken = RefusalToken("badDate");

/// `badSize`: A `search` size param isn't a size like `1 MB` or `500 KiB` (`field` and `got` say which).
pub(crate) const BAD_SIZE: RefusalToken = RefusalToken("badSize");

/// `cancelled`: Stop took the question or the call down before a person answered, or cloud AI went off while `ai_search` was out.
pub const CANCELLED: RefusalToken = RefusalToken("cancelled");

/// `changedWhileAsking`: What a person said yes to no longer describes what's there, or nobody was asked about what's there now (an end only just came online), so nothing ran.
pub(crate) const CHANGED_WHILE_ASKING: RefusalToken = RefusalToken("changedWhileAsking");

/// `cloudAiNotAllowed`: Cloud AI is off in the settings, and only a person can switch it on.
pub(crate) const CLOUD_AI_NOT_ALLOWED: RefusalToken = RefusalToken("cloudAiNotAllowed");

/// `declined`: The person said no.
pub const DECLINED: RefusalToken = RefusalToken("declined");

/// `devOnly`: The tool never runs for the agent: a person answers it in Cmdr.
pub(crate) const DEV_ONLY: RefusalToken = RefusalToken("devOnly");

/// `deviceDisconnectRefused`: An eject: the device wouldn't disconnect.
pub(crate) const DEVICE_DISCONNECT_REFUSED: RefusalToken = RefusalToken("deviceDisconnectRefused");

/// `different_container`: `unlock`: the password prompt that's up asks about another archive than the one named.
pub(crate) const DIFFERENT_CONTAINER: RefusalToken = RefusalToken("different_container");

/// `directConnectionOff`: A person switched Cmdr's direct SMB connections off, for this share or for all of them, and only a person can connect it directly.
pub(crate) const DIRECT_CONNECTION_OFF: RefusalToken = RefusalToken("directConnectionOff");

/// `directModeOff`: An outside client needs direct mode for this tool.
pub const DIRECT_MODE_OFF: RefusalToken = RefusalToken("directModeOff");

/// `expired`: Nobody answered the question in time.
pub(crate) const EXPIRED: RefusalToken = RefusalToken("expired");

/// `folderStalled`: A pane's folder stopped answering mid-read.
pub const FOLDER_STALLED: RefusalToken = RefusalToken("folderStalled");

/// `heldBeforeEject`: An eject: something holds the volume open.
pub(crate) const HELD_BEFORE_EJECT: RefusalToken = RefusalToken("heldBeforeEject");

/// `invalidParams`: A call's params don't fit the tool: the schema gate refused them (`unknownProperties`, `misplacedProperties`, `missingProperties`, `accepted`), or a typed tool's request didn't decode or failed a check past decoding (`field`, `got` (absent when the field was), and `takes` say which and what it takes). The model gets the tool's schema back.
pub const INVALID_PARAMS: RefusalToken = RefusalToken("invalidParams");

/// `invalidValue`: A setting's value isn't one the setting takes.
pub const INVALID_VALUE: RefusalToken = RefusalToken("invalidValue");

/// `isARollback`: The operation is itself a rollback, and a rollback is never rolled back.
pub(crate) const IS_A_ROLLBACK: RefusalToken = RefusalToken("isARollback");

/// `managedByOrganization`: The organization's policy sets this setting (or refuses an AI request with no finer rule), so nobody can change it here.
pub(crate) const MANAGED_BY_ORGANIZATION: RefusalToken = RefusalToken("managedByOrganization");

/// `nameNotJoinable`: A proposed rename's name can't be joined to its folder.
pub(crate) const NAME_NOT_JOINABLE: RefusalToken = RefusalToken("nameNotJoinable");

/// `nameRefused`: A dialog took the confirm but refused the name, and stays open.
pub(crate) const NAME_REFUSED: RefusalToken = RefusalToken("nameRefused");

/// `needsAdministrator`: An eject needs an administrator's password.
pub(crate) const NEEDS_ADMINISTRATOR: RefusalToken = RefusalToken("needsAdministrator");

/// `needsMoveDialog`: The rename copies too much to start unasked, so it moved on to the Move dialog.
pub(crate) const NEEDS_MOVE_DIALOG: RefusalToken = RefusalToken("needsMoveDialog");

/// `noSelection`: The tool acts on a pane's selection, and the pane has none.
pub(crate) const NO_SELECTION: RefusalToken = RefusalToken("noSelection");

/// `noTrashHere` (from `trash_items`): Nothing there can go to the Trash (a network share, a phone, a server, or inside an archive has none), and no agent deletes for good, so nothing happened; `path` names the item.
pub(crate) const NO_TRASH_HERE: RefusalToken = RefusalToken("noTrashHere");

/// `noWindow`: Cmdr has no window to ask in or act on right now.
pub(crate) const NO_WINDOW: RefusalToken = RefusalToken("noWindow");

/// `no_password_prompt`: `unlock`: no password prompt is up.
pub(crate) const NO_PASSWORD_PROMPT: RefusalToken = RefusalToken("no_password_prompt");

/// `no_pending_conflict`: `resolve_conflict`: the operation isn't waiting on a name clash.
pub(crate) const NO_PENDING_CONFLICT: RefusalToken = RefusalToken("no_pending_conflict");

/// `no_quit_pending`: `quit`: no quit is waiting to be confirmed.
pub(crate) const NO_QUIT_PENDING: RefusalToken = RefusalToken("no_quit_pending");

/// `offsetPastLiveCap` (from `list_dir`): A live read keeps only its first entries (`cap`), so a page starting at `offset` is past them; list a subfolder or search.
pub(crate) const OFFSET_PAST_LIVE_CAP: RefusalToken = RefusalToken("offsetPastLiveCap");

/// `notAnSmbVolume`: An eject: the volume isn't an SMB share.
pub(crate) const NOT_AN_SMB_VOLUME: RefusalToken = RefusalToken("notAnSmbVolume");

/// `notAsking` (from `queue` and `queue_move_locked`): An answer to a question the operation isn't asking; `question` is `sourcesGone` or `lockedSources`.
pub(crate) const NOT_ASKING: RefusalToken = RefusalToken("notAsking");

/// `notControllable` (from `queue` and `queue_move_locked`): The id isn't a queued, running, or paused operation (it may be journaled or a retained failure).
pub(crate) const NOT_CONTROLLABLE: RefusalToken = RefusalToken("notControllable");

/// `notEjectable`: An eject: the volume can't be ejected.
pub(crate) const NOT_EJECTABLE: RefusalToken = RefusalToken("notEjectable");

/// `notWaiting` (from `queue`): `start_now`, and the operation isn't waiting in the queue.
pub(crate) const NOT_WAITING: RefusalToken = RefusalToken("notWaiting");

/// `orderMatters` (from `queue`): `start_now`, and the operation works, or may work, with the same files as an unfinished one ahead of it; only a person can start it early.
pub(crate) const ORDER_MATTERS: RefusalToken = RefusalToken("orderMatters");

/// `sameArchive` (from `queue`): `start_now`, and an operation that already runs or is paused rewrites the same archive; nobody can start it early.
pub(crate) const SAME_ARCHIVE: RefusalToken = RefusalToken("sameArchive");

/// `driveEjecting` (from `queue`): `start_now`, and one of the operation's drives is being ejected.
pub(crate) const DRIVE_EJECTING: RefusalToken = RefusalToken("driveEjecting");

/// `notPaused` (from `queue`): `resume` found an operation that isn't paused (queued, or already over).
pub(crate) const NOT_PAUSED: RefusalToken = RefusalToken("notPaused");

/// `notResponding`: An eject: the volume stopped responding.
pub(crate) const NOT_RESPONDING: RefusalToken = RefusalToken("notResponding");

/// `notRollbackable`: The operation can't be rolled back (its detail says why).
pub(crate) const NOT_ROLLBACKABLE: RefusalToken = RefusalToken("notRollbackable");

/// `needsPerson` (from a transfer or a rollback): The call needs a person's yes, and nobody was asked (direct mode). A transfer takes protected ground along or merges into it (`cautions` says which); a rollback is of an operation the caller's own kind didn't start (`startedBy` says who did).
pub(crate) const NEEDS_PERSON: RefusalToken = RefusalToken("needsPerson");

/// `notRunning` (from `queue`): `pause` found an operation that isn't running (queued, or already over).
pub const NOT_RUNNING: RefusalToken = RefusalToken("notRunning");

/// `notSettableOverMcp`: The setting can't be changed through the agent door.
pub(crate) const NOT_SETTABLE_OVER_MCP: RefusalToken = RefusalToken("notSettableOverMcp");

/// `notStarted`: A dialog took the confirm but started nothing, and stays open.
pub(crate) const NOT_STARTED: RefusalToken = RefusalToken("notStarted");

/// `not_locked`: `unlock`: the archive isn't locked.
pub(crate) const NOT_LOCKED: RefusalToken = RefusalToken("not_locked");

/// `nothingReady`: A proposal has no rename that's ready.
pub(crate) const NOTHING_READY: RefusalToken = RefusalToken("nothingReady");

/// `onboardingNeedsPerson`: The onboarding wizard holds the AI setup, so a person opens it themselves.
pub(crate) const ONBOARDING_NEEDS_PERSON: RefusalToken = RefusalToken("onboardingNeedsPerson");

/// `onlyOffOverMcp`: The setting can only be switched off through the agent door.
pub(crate) const ONLY_OFF_OVER_MCP: RefusalToken = RefusalToken("onlyOffOverMcp");

/// `onlyTab`: `tab move`: the pane's only tab stays.
pub(crate) const ONLY_TAB: RefusalToken = RefusalToken("onlyTab");

/// `osDeclined`: An eject: the OS declined.
pub(crate) const OS_DECLINED: RefusalToken = RefusalToken("osDeclined");

/// `pathEmpty`: A path field was empty.
pub(crate) const PATH_EMPTY: RefusalToken = RefusalToken("pathEmpty");

/// `pathLeadsOffVolume`: A write's place leads through a link onto another volume.
pub(crate) const PATH_LEADS_OFF_VOLUME: RefusalToken = RefusalToken("pathLeadsOffVolume");

/// `pathNotAPath`: A path field's text names no place.
pub(crate) const PATH_NOT_A_PATH: RefusalToken = RefusalToken("pathNotAPath");

/// `pathOffRoot`: A `..` climbs above its volume's root.
pub(crate) const PATH_OFF_ROOT: RefusalToken = RefusalToken("pathOffRoot");

/// `pathRelative`: A relative path with no folder to start from.
pub(crate) const PATH_RELATIVE: RefusalToken = RefusalToken("pathRelative");

/// `pathUnanswered`: The volume couldn't say where a `..` leads.
pub const PATH_UNANSWERED: RefusalToken = RefusalToken("pathUnanswered");

/// `permanentDelete`: A delete dialog would delete permanently, which never runs in the background.
pub(crate) const PERMANENT_DELETE: RefusalToken = RefusalToken("permanentDelete");

/// `protected`: The text holds something Cmdr never hands to AI tools (its `kind` names which), or an item a transfer would act on is such a thing (`side`, `path`, and `kind` say which): copying, moving, compressing, or renaming it out is a read by another name.
pub(crate) const PROTECTED: RefusalToken = RefusalToken("protected");

/// `refusedInBackground`: The tool runs only when a person asked for the turn, and Cmdr started this one.
pub(crate) const REFUSED_IN_BACKGROUND: RefusalToken = RefusalToken("refusedInBackground");

/// `remoteNotConnected`: An eject: the remote isn't connected.
pub(crate) const REMOTE_NOT_CONNECTED: RefusalToken = RefusalToken("remoteNotConnected");

/// `rowsChanged`: A row number came with an old `rowRevision`: the pane's rows changed since, so the number may be another file now, and nothing happened. Read `cmdr://state` again for the rows and their revision, or name the file.
pub(crate) const ROWS_CHANGED: RefusalToken = RefusalToken("rowsChanged");

/// `rowsUnsettled`: The pane's rows wouldn't hold still (a folder that keeps changing, a re-sort, or a load that outlasted the call), so nobody can say which files its row numbers mean. Read `cmdr://state` and ask again.
pub(crate) const ROWS_UNSETTLED: RefusalToken = RefusalToken("rowsUnsettled");

/// `scopeSpansVolumes`: A `search` scope names paths on more than one volume (`volumeIds`); a search covers one drive at a time.
pub(crate) const SCOPE_SPANS_VOLUMES: RefusalToken = RefusalToken("scopeSpansVolumes");

/// `selection`: A rollback's item selection can't run (its detail says why).
pub(crate) const SELECTION: RefusalToken = RefusalToken("selection");

/// `setByTheme`: The theme sets this setting.
pub(crate) const SET_BY_THEME: RefusalToken = RefusalToken("setByTheme");

/// `settledMeanwhile` (from `queue` and `queue_move_locked`): The operation settled before the answer arrived.
pub(crate) const SETTLED_MEANWHILE: RefusalToken = RefusalToken("settledMeanwhile");

/// `stale_answer`: `resolve_conflict`: the operation moved past that clash.
pub(crate) const STALE_ANSWER: RefusalToken = RefusalToken("stale_answer");

/// `tabLimitReached`: `tab move`: the target pane is at its tab limit.
pub(crate) const TAB_LIMIT_REACHED: RefusalToken = RefusalToken("tabLimitReached");

/// `tabNotFound`: `tab move`: the tab is gone.
pub(crate) const TAB_NOT_FOUND: RefusalToken = RefusalToken("tabNotFound");

/// `tabPinned`: `tab move`: a pinned tab doesn't move.
pub(crate) const TAB_PINNED: RefusalToken = RefusalToken("tabPinned");

/// `timedOut`: An eject: the volume didn't answer in time.
pub(crate) const TIMED_OUT_EJECT: RefusalToken = RefusalToken("timedOut");

/// `timed_out`: `unlock`: the password check ran out of time.
pub(crate) const TIMED_OUT: RefusalToken = RefusalToken("timed_out");

/// `tooMany`: A proposal has more renames than the cap.
pub(crate) const TOO_MANY: RefusalToken = RefusalToken("tooMany");

/// `unavailable` (from the typed tools in `cmdr-agent-tools`): This host didn't supply what the tool reads; `seam` names it.
pub const UNAVAILABLE: RefusalToken = RefusalToken("unavailable");

/// `unexpected`: An eject: something the OS didn't explain.
pub(crate) const UNEXPECTED: RefusalToken = RefusalToken("unexpected");

/// `unknownOperation`: No operation with this id in the journal (rollback's engine spelling, which `operations_get` shares, riding `data.refusal` from both). `resolve_conflict`'s snake_case twin means "not live".
pub(crate) const UNKNOWN_OPERATION: RefusalToken = RefusalToken("unknownOperation");

/// `unknownResource`: `read_resource` got a `cmdr://` URI it doesn't know.
pub(crate) const UNKNOWN_RESOURCE: RefusalToken = RefusalToken("unknownResource");

/// `unknownSetting`: No setting has this id.
pub(crate) const UNKNOWN_SETTING: RefusalToken = RefusalToken("unknownSetting");

/// `unknown_operation`: `resolve_conflict`: the id isn't a queued, running, or paused operation.
pub(crate) const UNKNOWN_OPERATION_NOT_LIVE: RefusalToken = RefusalToken("unknown_operation");

/// `unmountRefused`: An eject: the unmount was refused.
pub(crate) const UNMOUNT_REFUSED: RefusalToken = RefusalToken("unmountRefused");

/// `unreachable`: `unlock`: the archive couldn't be reached.
pub(crate) const UNREACHABLE: RefusalToken = RefusalToken("unreachable");

/// `volumeNotFound`: No volume has this id or name (`select_volume`, with `availableVolumes`; an eject of one that's gone).
pub(crate) const VOLUME_NOT_FOUND: RefusalToken = RefusalToken("volumeNotFound");

/// `volumeUnavailable`: A volume the rollback needs isn't connected.
pub(crate) const VOLUME_UNAVAILABLE: RefusalToken = RefusalToken("volumeUnavailable");

/// `windowSilent`: The window didn't answer in time.
pub(crate) const WINDOW_SILENT: RefusalToken = RefusalToken("windowSilent");

/// `destinationExists` (from `compress_items`): Something is already at the archive's path; an archive is never replaced, so nothing was written. `path` names it.
pub(crate) const DESTINATION_EXISTS: RefusalToken = RefusalToken("destinationExists");

/// `mutationRefused` (from `rename_items`): The volume refused the rename; `error` is its typed reason.
pub(crate) const MUTATION_REFUSED: RefusalToken = RefusalToken("mutationRefused");

/// `nameNotPlain` (from `rename_items` and `compress_items`): A name an agent chose isn't one plain, visible name (a separator, `..`, a control or invisible character); `why` says which rule it breaks.
pub(crate) const NAME_NOT_PLAIN: RefusalToken = RefusalToken("nameNotPlain");

/// `notUndoable` (from `rename_items` and `compress_items`): Undo can't reverse all of it and nobody was asked (direct mode), so it doesn't run; `reversibility` says why.
pub(crate) const NOT_UNDOABLE: RefusalToken = RefusalToken("notUndoable");

/// `restoreUnchecked` (from `operations_rollback`): The operation has too many entries to check where each would go back, so nothing happened; `operationId` names it. The user can roll it back in Cmdr.
pub(crate) const RESTORE_UNCHECKED: RefusalToken = RefusalToken("restoreUnchecked");

/// `sourceChanged` (from `rename_items` and `compress_items`): A source isn't what it was when the write was planned (or when the person said yes), so nothing happened; `path` names it.
pub(crate) const SOURCE_CHANGED: RefusalToken = RefusalToken("sourceChanged");

/// `alreadyExists` (from `create_folder`, `create_file`, and `rename_items`): Something already holds that name there (under another Unicode spelling too), or two renames would land on it; nothing was created or renamed.
pub(crate) const ALREADY_EXISTS: RefusalToken = RefusalToken("alreadyExists");

/// `fileLocked` (from `create_folder` and `create_file`): macOS's user-immutable flag ("Locked" in Get Info) is set on the folder.
pub(crate) const FILE_LOCKED: RefusalToken = RefusalToken("fileLocked");

/// `nameEmpty` (from `create_folder` and `create_file`): The name is blank, or only whitespace.
pub(crate) const NAME_EMPTY: RefusalToken = RefusalToken("nameEmpty");

/// `nameNotAllowed` (from `create_folder`, `create_file`, and `rename_items`): The volume doesn't take the name (a `/`, a null byte, or a rule of its own); `reason` says which.
pub(crate) const NAME_NOT_ALLOWED: RefusalToken = RefusalToken("nameNotAllowed");

/// `nothingTagged` (from `tag_items`): Every file was left alone, since none had existing tags Cmdr could read whole (`skipped` names them).
pub(crate) const NOTHING_TAGGED: RefusalToken = RefusalToken("nothingTagged");

/// `parentNotFound` (from `create_folder` and `create_file`): The folder to create in isn't there any more.
pub(crate) const PARENT_NOT_FOUND: RefusalToken = RefusalToken("parentNotFound");

/// `parentNotWritable` (from `create_folder` and `create_file`): The folder to create in refuses writes.
pub(crate) const PARENT_NOT_WRITABLE: RefusalToken = RefusalToken("parentNotWritable");

/// `sipProtected` (from `create_folder` and `create_file`): System Integrity Protection owns the path; no permission grant unlocks it.
pub(crate) const SIP_PROTECTED: RefusalToken = RefusalToken("sipProtected");

/// `sourceUnavailable` (from a transfer): A source couldn't be read when the write was planned; `path` names it and `state` says `gone` or `unreadable`.
pub(crate) const SOURCE_UNAVAILABLE: RefusalToken = RefusalToken("sourceUnavailable");

/// `sourceUnchecked` (from a transfer): Nothing proved where a source is (a hung mount, no native spelling), so it failed closed.
pub(crate) const SOURCE_UNCHECKED: RefusalToken = RefusalToken("sourceUnchecked");

/// `sourcesSpanVolumes` (from `tag_items` and a transfer): The paths are on more than one volume; `groups` names each group. One call is one operation and one undo, so send a call per volume.
pub(crate) const SOURCES_SPAN_VOLUMES: RefusalToken = RefusalToken("sourcesSpanVolumes");

/// `stillRunning` (from `operations_rollback`): The operation hasn't finished, so there's nothing to take back yet; `operationId` names it, and `queue` cancel stops it first.
pub(crate) const STILL_RUNNING: RefusalToken = RefusalToken("stillRunning");

/// `storageFull` (from `create_folder` and `create_file`): The volume is full.
pub(crate) const STORAGE_FULL: RefusalToken = RefusalToken("storageFull");

/// `volumeUnreachable` (from `create_folder` and `create_file`): The volume went away or didn't answer (a share that dropped, a phone unplugged).
pub(crate) const VOLUME_UNREACHABLE: RefusalToken = RefusalToken("volumeUnreachable");

/// `writeProtected` (from `create_folder`, `create_file`, a transfer, and the pane `mkdir` / `mkfile`): The place takes no new entry from an agent: credentials, a browser profile, a message store, Cmdr's own data, or an autostart place (a launch agent, a shell's startup file, a repository's hooks); `kind` names which.
pub(crate) const WRITE_PROTECTED: RefusalToken = RefusalToken("writeProtected");

/// `writeTargetUnchecked` (from `create_folder`, `create_file`, a transfer, and the pane `mkdir` / `mkfile`): Nothing proved where the place is (a hung mount, no native spelling), so the write failed closed.
pub(crate) const WRITE_TARGET_UNCHECKED: RefusalToken = RefusalToken("writeTargetUnchecked");

/// `archiveUnreadable` (from `extract_archive`): Cmdr couldn't read the archive (damaged, an unsupported format, or too large to open); nothing happened.
pub(crate) const ARCHIVE_UNREADABLE: RefusalToken = RefusalToken("archiveUnreadable");

/// `emptyArchive` (from `extract_archive`): The archive, or the folder inside it, holds nothing to extract (an empty archive, or one whose every name was rejected as unsafe).
pub(crate) const EMPTY_ARCHIVE: RefusalToken = RefusalToken("emptyArchive");

/// `encrypted` (from `extract_archive`): An entry (or the archive's own header) is password protected, and no agent supplies a password; tell the user to extract it in Cmdr.
pub(crate) const ENCRYPTED: RefusalToken = RefusalToken("encrypted");

/// `looksLikeBomb` (from `extract_archive`): The archive's directory has a zip bomb's shape (`sign`: `ratio`, `entryRatio`, `nestedArchive`, or `overlap`; `declaredBytes` from `packedBytes`); `force: true` extracts it anyway, still stopping before the destination's free space runs out.
pub(crate) const LOOKS_LIKE_BOMB: RefusalToken = RefusalToken("looksLikeBomb");

/// `notAFolder` (from `extract_archive`): The path is a file inside an archive; extract its folder, or copy the file out with `copy_items`.
pub(crate) const NOT_A_FOLDER: RefusalToken = RefusalToken("notAFolder");

/// `notAnArchive` (from `extract_archive`): The path isn't an archive Cmdr opens, or a folder inside one; `copy_items` copies plain files.
pub(crate) const NOT_AN_ARCHIVE: RefusalToken = RefusalToken("notAnArchive");

/// `tooLarge` (from `extract_archive`): The archive declares more bytes than one agent extract takes (`mostBytes`); extract a folder inside it, or ask the user to extract it in Cmdr.
pub(crate) const TOO_LARGE: RefusalToken = RefusalToken("tooLarge");

/// `tooManyEntries` (from `extract_archive`): The archive holds more entries than one agent extract takes (`entries` found, `most` allowed); extract a folder inside it, or ask the user to extract it in Cmdr.
pub(crate) const TOO_MANY_ENTRIES: RefusalToken = RefusalToken("tooManyEntries");

/// Every token, sorted by spelling.
pub(crate) const ALL: &[RefusalToken] = &[
    AGENT_NOT_ALLOWED,
    AI_OFF,
    ALREADY_EDITING,
    ALREADY_EXISTS,
    ALREADY_ROLLED_BACK,
    ALREADY_ROLLING_BACK,
    AMBIGUOUS_NAME,
    AMBIGUOUS_VOLUME_NAME,
    ARCHIVE_UNREADABLE,
    ASK_CMDR_ONLY,
    BAD_DATE,
    BAD_SIZE,
    BUSY,
    CANCELLED,
    CHANGED_WHILE_ASKING,
    CLOUD_AI_NOT_ALLOWED,
    CLOUD_AI_OFF,
    CONTENTS_NOT_GRANTED,
    DECLINED,
    DESTINATION,
    DESTINATION_CHANGED,
    DESTINATION_EXISTS,
    DEV_ONLY,
    DEVICE_DISCONNECT_REFUSED,
    DIALOG_OPEN,
    DIFFERENT_CONTAINER,
    DIRECT_CONNECTION_OFF,
    DIRECT_MODE_OFF,
    DRIVE_EJECTING,
    EMPTY_ARCHIVE,
    ENCRYPTED,
    ENGINE_REFUSED,
    EXPIRED,
    FILE_LOCKED,
    FOLDER_STALLED,
    HELD_BEFORE_EJECT,
    HOLDS_CMDR_DATA,
    HOME_FOLDER,
    HOST_NOT_ALLOWED,
    INVALID_PARAMS,
    INVALID_SPEC,
    INVALID_VALUE,
    IS_A_ROLLBACK,
    LOOKS_LIKE_BOMB,
    MANAGED_BY_ORGANIZATION,
    MUTATION_REFUSED,
    NAME_EMPTY,
    NAME_NOT_ALLOWED,
    NAME_NOT_JOINABLE,
    NAME_NOT_PLAIN,
    NAME_REFUSED,
    NEEDS_ADMINISTRATOR,
    NEEDS_GRANT,
    NEEDS_MOVE_DIALOG,
    NEEDS_PERSON,
    NO_SELECTION,
    NO_TRASH_HERE,
    NO_WINDOW,
    NO_PASSWORD_PROMPT,
    NO_PENDING_CONFLICT,
    NO_QUIT_PENDING,
    NOT_A_FOLDER,
    NOT_AN_ARCHIVE,
    NOT_AN_SMB_VOLUME,
    NOT_ASKING,
    NOT_CONTROLLABLE,
    NOT_EJECTABLE,
    NOT_PAUSED,
    NOT_RESPONDING,
    NOT_ROLLBACKABLE,
    NOT_RUNNING,
    NOT_SETTABLE_OVER_MCP,
    NOT_STARTED,
    NOT_UNDOABLE,
    NOT_WAITING,
    NOT_LOCKED,
    NOTHING_OPENED,
    NOTHING_READY,
    NOTHING_TAGGED,
    OFFSET_PAST_LIVE_CAP,
    ONBOARDING_NEEDS_PERSON,
    ONLY_OFF_OVER_MCP,
    ONLY_TAB,
    ORDER_MATTERS,
    OS_DECLINED,
    OUTSIDE_GRANT,
    PANE_MOVED,
    PANE_OUTSIDE_GRANT,
    PANE_UNKNOWN,
    PARENT_NOT_FOUND,
    PARENT_NOT_WRITABLE,
    PATH_EMPTY,
    PATH_LEADS_OFF_VOLUME,
    PATH_NOT_A_PATH,
    PATH_OFF_ROOT,
    PATH_RELATIVE,
    PATH_UNANSWERED,
    PERMANENT_DELETE,
    PROTECTED,
    QUERY_REFUSED,
    READ_ONLY,
    REFUSED_IN_BACKGROUND,
    REMOTE_NOT_CONNECTED,
    RESTORE_UNCHECKED,
    ROWS_CHANGED,
    ROWS_UNSETTLED,
    SAME_ARCHIVE,
    SCOPE_SPANS_VOLUMES,
    SELECTION,
    SET_BY_THEME,
    SETTLED_MEANWHILE,
    SIP_PROTECTED,
    SOCKET_ONLY,
    SOMETHING_ELSE,
    SOURCE,
    SOURCE_CHANGED,
    SOURCE_UNAVAILABLE,
    SOURCE_UNCHECKED,
    SOURCES_SPAN_VOLUMES,
    STALE_ANSWER,
    STILL_RUNNING,
    STORAGE_FULL,
    TAB_LIMIT_REACHED,
    TAB_NOT_FOUND,
    TAB_PINNED,
    TIMED_OUT_EJECT,
    TIMED_OUT,
    TOO_LARGE,
    TOO_MANY,
    TOO_MANY_ENTRIES,
    UNAVAILABLE,
    UNEXPECTED,
    UNKNOWN_OPERATION,
    UNKNOWN_RESOURCE,
    UNKNOWN_SETTING,
    UNKNOWN_OPERATION_NOT_LIVE,
    UNMOUNT_REFUSED,
    UNREACHABLE,
    UNSCOPED_TOOL,
    VOLUME_NOT_FOUND,
    VOLUME_UNAVAILABLE,
    VOLUME_UNREACHABLE,
    WINDOW_SILENT,
    WRITE_PROTECTED,
    WRITE_TARGET_UNCHECKED,
];

#[cfg(test)]
mod tests;
