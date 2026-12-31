//! Every refusal token the agent door speaks, once: [`ALL`] is the list, and each constant's doc is
//! the token's one meaning.
//!
//! A token means one thing across every door and every tool (`docs/specs/typed-core-plan.md`
//! § 1), ends a `cmdr <verb>` with one exit code (`docs/specs/cli-output-contract.md`), and rides `data.refusal` alone: the app builds a refusal only through
//! `ToolError::refused(RefusalToken)`, and `ToolError::with_data` refuses a `refusal` or `reason`
//! key. The cells next to this file check that [`ALL`] is sorted and unique, that every token a
//! typed set produces is listed ([`super::policy::Refusal`], the path door's, the ask gate's, and the
//! crate's own typed tools'), and that nothing else writes the key.

use crate::exit_code::ExitCode::{self, *};

/// One refusal token, as it rides the wire, and the exit code a `cmdr <verb>` it refuses ends with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusalToken {
    wire: &'static str,
    exit: ExitCode,
}

/// The token `wire`. Its exit code is [`Refused`] unless [`RefusalToken::exits`] says another.
const fn refusal(wire: &'static str) -> RefusalToken {
    RefusalToken { wire, exit: Refused }
}

impl RefusalToken {
    /// The token's wire spelling.
    pub const fn as_str(self) -> &'static str {
        self.wire
    }

    /// Ends a `cmdr <verb>` with `exit`. ❗ A token never moves to another code once verbs have shipped.
    const fn exits(self, exit: ExitCode) -> Self {
        Self { exit, ..self }
    }

    /// The exit code a `cmdr <verb>` refused with this token ends with. `cmdr` reads it from its own
    /// `verbs.json`, which the tests write from here.
    #[cfg(test)]
    pub(crate) const fn exit_code(self) -> ExitCode {
        self.exit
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

impl serde::Serialize for RefusalToken {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.wire)
    }
}

impl PartialEq<&str> for RefusalToken {
    fn eq(&self, other: &&str) -> bool {
        self.wire == *other
    }
}

impl std::fmt::Display for RefusalToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.wire)
    }
}

/// `agentNotAllowed`: A person said "Don't allow" to this agent, so every call but `request_access` refuses until they change it in Cmdr.
pub(crate) const AGENT_NOT_ALLOWED: RefusalToken = refusal("agentNotAllowed").exits(OutsideTheGrant);

/// `contentsNotGranted`: The agent's grant doesn't include reading file contents.
pub(crate) const CONTENTS_NOT_GRANTED: RefusalToken = refusal("contentsNotGranted").exits(OutsideTheGrant);

/// `needsGrant`: The agent has no grant, so every call but `request_access` refuses; the refusal's facts say where its request stands.
pub(crate) const NEEDS_GRANT: RefusalToken = refusal("needsGrant").exits(OutsideTheGrant);

/// `outsideGrant`: A path the call names is outside the agent's grant (`field` and `path` as given say which).
pub(crate) const OUTSIDE_GRANT: RefusalToken = refusal("outsideGrant").exits(OutsideTheGrant);

/// `paneOutsideGrant`: The pane the call acts on, or where a navigating tool would take it, is outside the agent's grant.
pub(crate) const PANE_OUTSIDE_GRANT: RefusalToken = refusal("paneOutsideGrant");

/// `paneUnknown`: Cmdr can't tell where the pane is right now (no window, no state, or the check ran out of time), so it can't say it's inside the grant.
pub(crate) const PANE_UNKNOWN: RefusalToken = refusal("paneUnknown");

/// `socketOnly`: Only an outside agent connecting through `cmdr mcp` can do this.
pub(crate) const SOCKET_ONLY: RefusalToken = refusal("socketOnly");

/// `unscopedTool`: The tool can't keep to a grant's folders yet, so it refuses every outside agent.
pub(crate) const UNSCOPED_TOOL: RefusalToken = refusal("unscopedTool");

/// `askCmdrOnly`: Only Ask Cmdr runs the tool. An outside client normally hears that no such tool exists; this is the answer if one ever got past that.
pub(crate) const ASK_CMDR_ONLY: RefusalToken = refusal("askCmdrOnly");

/// `aiOff`: The organization's policy turns AI off, so nobody in the app can change it.
pub(crate) const AI_OFF: RefusalToken = refusal("aiOff");

/// `cloudAiOff`: The organization's policy turns cloud AI off, so nobody in the app can change it.
pub(crate) const CLOUD_AI_OFF: RefusalToken = refusal("cloudAiOff");

/// `hostNotAllowed`: The organization's policy doesn't allow this AI provider's host.
pub(crate) const HOST_NOT_ALLOWED: RefusalToken = refusal("hostNotAllowed");

/// `destination`: A dialog won't open because its destination can't take the write (the window's start gate); the message says why.
pub(crate) const DESTINATION: RefusalToken = refusal("destination");

/// `destinationChanged` (from a transfer): The destination isn't the place it was when the write was planned (a link was swapped in, or the folder was replaced), so nothing was written; `path` names it.
pub(crate) const DESTINATION_CHANGED: RefusalToken = refusal("destinationChanged");

/// `engineRefused` (from a transfer): The engine refused to start it; `error` is its typed reason.
pub(crate) const ENGINE_REFUSED: RefusalToken = refusal("engineRefused");

/// `holdsCmdrData` (from a transfer): An item that would move holds Cmdr's own data under it, or a folder would merge into that data; no agent does either, whoever agrees. `side` and `path` say which.
pub(crate) const HOLDS_CMDR_DATA: RefusalToken = refusal("holdsCmdrData");

/// `homeFolder`: A dialog won't open because the home folder is in the way (the window's home-folder guard).
pub(crate) const HOME_FOLDER: RefusalToken = refusal("homeFolder");

/// `nothingOpened`: A dialog never opened: the pane has nothing to act on right now.
pub(crate) const NOTHING_OPENED: RefusalToken = refusal("nothingOpened");

/// `queryRefused`: A `search` can't run the query as asked: an invalid pattern, or one that narrows nothing while ground still needs walking. The message says what to change.
pub(crate) const QUERY_REFUSED: RefusalToken = refusal("queryRefused").exits(WrongCommandLine);

/// `paneMoved`: A direct create was checked against one folder, and the pane held another when the window made it, so nothing was created.
pub(crate) const PANE_MOVED: RefusalToken = refusal("paneMoved");

/// `readOnly`: The place a write would land in is read-only: a dialog won't open (the window's start gate), or a create refuses (a read-only volume, a repository's `.git` view, an archive that can't be edited).
pub(crate) const READ_ONLY: RefusalToken = refusal("readOnly");

/// `source`: A dialog won't open because a source can't be acted on (the window's start gate); the message says why.
pub(crate) const SOURCE: RefusalToken = refusal("source");

/// `dialogOpen`: A dialog is open, so nothing new can start; `blockingDialog` names it.
pub(crate) const DIALOG_OPEN: RefusalToken = refusal("dialogOpen").exits(NoYes);

/// `invalidSpec`: `multi_rename`'s rename settings don't run: the mask doesn't compile, or its media fields need more files read than one call may; `specError` holds the typed detail.
pub(crate) const INVALID_SPEC: RefusalToken = refusal("invalidSpec");

/// `somethingElse`: The window refused with a token this list doesn't know.
pub(crate) const SOMETHING_ELSE: RefusalToken = refusal("somethingElse");

/// `ambiguousVolumeName`: A volume name matches more than one volume; `matchingVolumeIds` lists them.
pub(crate) const AMBIGUOUS_VOLUME_NAME: RefusalToken = refusal("ambiguousVolumeName");

/// `alreadyEditing`: A rename editor is already open on the item.
pub(crate) const ALREADY_EDITING: RefusalToken = refusal("alreadyEditing");

/// `alreadyRolledBack`: The operation was fully reversed already, so there's nothing to undo.
pub(crate) const ALREADY_ROLLED_BACK: RefusalToken = refusal("alreadyRolledBack");

/// `alreadyRollingBack`: The operation is being rolled back right now.
pub(crate) const ALREADY_ROLLING_BACK: RefusalToken = refusal("alreadyRollingBack");

/// `ambiguousName`: A name fits more than one item (several search results share it, or it's shown with U+FFFD placeholders), so it can't say which is meant.
pub(crate) const AMBIGUOUS_NAME: RefusalToken = refusal("ambiguousName");

/// `busy`: An eject was refused because the volume is in use.
pub(crate) const BUSY: RefusalToken = refusal("busy");

/// `badDate`: A `search` date param isn't an ISO date (`YYYY-MM-DD`) on or after 1970-01-01 (`field` and `got` say which); the message says why.
pub(crate) const BAD_DATE: RefusalToken = refusal("badDate").exits(WrongCommandLine);

/// `badSize`: A `search` size param isn't a size like `1 MB` or `500 KiB` (`field` and `got` say which).
pub(crate) const BAD_SIZE: RefusalToken = refusal("badSize").exits(WrongCommandLine);

/// `cancelled`: Stop took the question or the call down before a person answered, or cloud AI went off while `ai_search` was out.
pub const CANCELLED: RefusalToken = refusal("cancelled").exits(NoYes);

/// `changedWhileAsking`: What a person said yes to no longer describes what's there, or nobody was asked about what's there now (an end only just came online), so nothing ran.
pub(crate) const CHANGED_WHILE_ASKING: RefusalToken = refusal("changedWhileAsking").exits(NoYes);

/// `cloudAiNotAllowed`: Cloud AI is off in the settings, and only a person can switch it on.
pub(crate) const CLOUD_AI_NOT_ALLOWED: RefusalToken = refusal("cloudAiNotAllowed");

/// `declined`: The person said no.
pub const DECLINED: RefusalToken = refusal("declined").exits(NoYes);

/// `devOnly`: The tool never runs for the agent: a person answers it in Cmdr.
pub(crate) const DEV_ONLY: RefusalToken = refusal("devOnly");

/// `deviceDisconnectRefused`: An eject: the device wouldn't disconnect.
pub(crate) const DEVICE_DISCONNECT_REFUSED: RefusalToken = refusal("deviceDisconnectRefused");

/// `different_container`: `unlock`: the password prompt that's up asks about another archive than the one named.
pub(crate) const DIFFERENT_CONTAINER: RefusalToken = refusal("different_container");

/// `directConnectionOff`: A person switched Cmdr's direct SMB connections off, for this share or for all of them, and only a person can connect it directly.
pub(crate) const DIRECT_CONNECTION_OFF: RefusalToken = refusal("directConnectionOff");

/// `directModeOff`: An outside client needs direct mode for this tool.
pub const DIRECT_MODE_OFF: RefusalToken = refusal("directModeOff");

/// `expired`: Nobody answered the question in time.
pub(crate) const EXPIRED: RefusalToken = refusal("expired").exits(NoYes);

/// `folderStalled`: A pane's folder stopped answering mid-read.
pub const FOLDER_STALLED: RefusalToken = refusal("folderStalled");

/// `heldBeforeEject`: An eject: something holds the volume open.
pub(crate) const HELD_BEFORE_EJECT: RefusalToken = refusal("heldBeforeEject");

/// `invalidParams`: A call's params don't fit the tool: the schema gate refused them (`unknownProperties`, `misplacedProperties`, `missingProperties`, `accepted`), or a typed tool's request didn't decode or failed a check past decoding (`field`, `got` (absent when the field was), and `takes` say which and what it takes). The model gets the tool's schema back.
pub const INVALID_PARAMS: RefusalToken = refusal("invalidParams").exits(WrongCommandLine);

/// `invalidValue`: A setting's value isn't one the setting takes.
pub const INVALID_VALUE: RefusalToken = refusal("invalidValue").exits(WrongCommandLine);

/// `isARollback`: The operation is itself a rollback, and a rollback is never rolled back.
pub(crate) const IS_A_ROLLBACK: RefusalToken = refusal("isARollback");

/// `managedByOrganization`: The organization's policy sets this setting (or refuses an AI request with no finer rule), so nobody can change it here.
pub(crate) const MANAGED_BY_ORGANIZATION: RefusalToken = refusal("managedByOrganization");

/// `nameNotJoinable`: A proposed rename's name can't be joined to its folder.
pub(crate) const NAME_NOT_JOINABLE: RefusalToken = refusal("nameNotJoinable");

/// `nameRefused`: A dialog took the confirm but refused the name, and stays open.
pub(crate) const NAME_REFUSED: RefusalToken = refusal("nameRefused");

/// `needsAdministrator`: An eject needs an administrator's password.
pub(crate) const NEEDS_ADMINISTRATOR: RefusalToken = refusal("needsAdministrator");

/// `needsMoveDialog`: The rename copies too much to start unasked, so it moved on to the Move dialog.
pub(crate) const NEEDS_MOVE_DIALOG: RefusalToken = refusal("needsMoveDialog");

/// `noSelection`: The tool acts on a pane's selection, and the pane has none.
pub(crate) const NO_SELECTION: RefusalToken = refusal("noSelection");

/// `noTrashHere` (from `trash`): Nothing there can go to the Trash (a network share, a phone, a server, or inside an archive has none), and no agent deletes for good, so nothing happened; `path` names the item.
pub(crate) const NO_TRASH_HERE: RefusalToken = refusal("noTrashHere");

/// `noWindow`: Cmdr has no window to ask in or act on right now.
pub(crate) const NO_WINDOW: RefusalToken = refusal("noWindow").exits(NoYes);

/// `no_password_prompt`: `unlock`: no password prompt is up.
pub(crate) const NO_PASSWORD_PROMPT: RefusalToken = refusal("no_password_prompt");

/// `no_pending_conflict`: `resolve_conflict`: the operation isn't waiting on a name clash.
pub(crate) const NO_PENDING_CONFLICT: RefusalToken = refusal("no_pending_conflict");

/// `no_quit_pending`: `quit`: no quit is waiting to be confirmed.
pub(crate) const NO_QUIT_PENDING: RefusalToken = refusal("no_quit_pending");

/// `offsetPastLiveCap` (from `list_dir`): A live read keeps only its first entries (`cap`), so a page starting at `offset` is past them; list a subfolder or search.
pub(crate) const OFFSET_PAST_LIVE_CAP: RefusalToken = refusal("offsetPastLiveCap");

/// `notAnSmbVolume`: An eject: the volume isn't an SMB share.
pub(crate) const NOT_AN_SMB_VOLUME: RefusalToken = refusal("notAnSmbVolume");

/// `notAsking` (from `queue` and `queue_move_locked`): An answer to a question the operation isn't asking; `question` is `sourcesGone` or `lockedSources`.
pub(crate) const NOT_ASKING: RefusalToken = refusal("notAsking");

/// `notControllable` (from `queue` and `queue_move_locked`): The id isn't a queued, running, or paused operation (it may be journaled or a retained failure).
pub(crate) const NOT_CONTROLLABLE: RefusalToken = refusal("notControllable").exits(NotThere);

/// `notEjectable`: An eject: the volume can't be ejected.
pub(crate) const NOT_EJECTABLE: RefusalToken = refusal("notEjectable");

/// `notWaiting` (from `queue`): `start_now`, and the operation isn't waiting in the queue.
pub(crate) const NOT_WAITING: RefusalToken = refusal("notWaiting");

/// `orderMatters` (from `queue`): `start_now`, and the operation works, or may work, with the same files as an unfinished one ahead of it; only a person can start it early.
pub(crate) const ORDER_MATTERS: RefusalToken = refusal("orderMatters");

/// `rewritesSameFile` (from `queue`): `start_now`, and an operation that already runs or is paused rewrites the same file (an archive, or one edited in the person's own app); nobody can start it early.
pub(crate) const REWRITES_SAME_FILE: RefusalToken = refusal("rewritesSameFile");

/// `driveEjecting` (from `queue`): `start_now`, and one of the operation's drives is being ejected.
pub(crate) const DRIVE_EJECTING: RefusalToken = refusal("driveEjecting");

/// `notPaused` (from `queue`): `resume` found an operation that isn't paused (queued, or already over).
pub(crate) const NOT_PAUSED: RefusalToken = refusal("notPaused");

/// `notResponding`: An eject: the volume stopped responding.
pub(crate) const NOT_RESPONDING: RefusalToken = refusal("notResponding");

/// `notRollbackable`: The operation can't be rolled back (its detail says why).
pub(crate) const NOT_ROLLBACKABLE: RefusalToken = refusal("notRollbackable");

/// `needsPerson` (from a transfer or a rollback): The call needs a person's yes, and nobody was asked (direct mode). A transfer takes protected ground along or merges into it (`cautions` says which); a rollback is of an operation the caller's own kind didn't start (`startedBy` says who did).
pub(crate) const NEEDS_PERSON: RefusalToken = refusal("needsPerson").exits(NoYes);

/// `notRunning` (from `queue`): `pause` found an operation that isn't running (queued, or already over).
pub const NOT_RUNNING: RefusalToken = refusal("notRunning");

/// `notSettableOverMcp`: The setting can't be changed through the agent door.
pub(crate) const NOT_SETTABLE_OVER_MCP: RefusalToken = refusal("notSettableOverMcp");

/// `notStarted`: A dialog took the confirm but started nothing, and stays open.
pub(crate) const NOT_STARTED: RefusalToken = refusal("notStarted");

/// `not_locked`: `unlock`: the archive isn't locked.
pub(crate) const NOT_LOCKED: RefusalToken = refusal("not_locked");

/// `nothingReady`: A proposal has no rename that's ready.
pub(crate) const NOTHING_READY: RefusalToken = refusal("nothingReady");

/// `onboardingNeedsPerson`: The onboarding wizard holds the AI setup, so a person opens it themselves.
pub(crate) const ONBOARDING_NEEDS_PERSON: RefusalToken = refusal("onboardingNeedsPerson");

/// `onlyOffOverMcp`: The setting can only be switched off through the agent door.
pub(crate) const ONLY_OFF_OVER_MCP: RefusalToken = refusal("onlyOffOverMcp");

/// `onlyTab`: `tab move`: the pane's only tab stays.
pub(crate) const ONLY_TAB: RefusalToken = refusal("onlyTab");

/// `osDeclined`: An eject: the OS declined.
pub(crate) const OS_DECLINED: RefusalToken = refusal("osDeclined");

/// `pathEmpty`: A path field was empty.
pub(crate) const PATH_EMPTY: RefusalToken = refusal("pathEmpty").exits(WrongCommandLine);

/// `pathLeadsOffVolume`: A write's place leads through a link onto another volume.
pub(crate) const PATH_LEADS_OFF_VOLUME: RefusalToken = refusal("pathLeadsOffVolume");

/// `pathNotAPath`: A path field's text names no place.
pub(crate) const PATH_NOT_A_PATH: RefusalToken = refusal("pathNotAPath").exits(WrongCommandLine);

/// `pathOffRoot`: A `..` climbs above its volume's root.
pub(crate) const PATH_OFF_ROOT: RefusalToken = refusal("pathOffRoot").exits(WrongCommandLine);

/// `pathRelative`: A relative path with no folder to start from.
pub(crate) const PATH_RELATIVE: RefusalToken = refusal("pathRelative").exits(WrongCommandLine);

/// `pathUnanswered`: The volume couldn't say where a `..` leads.
pub const PATH_UNANSWERED: RefusalToken = refusal("pathUnanswered");

/// `permanentDelete`: A delete dialog would delete permanently, which never runs in the background.
pub(crate) const PERMANENT_DELETE: RefusalToken = refusal("permanentDelete");

/// `protected`: The text holds something Cmdr never hands to AI tools (its `kind` names which), or an item a transfer would act on is such a thing (`side`, `path`, and `kind` say which): copying, moving, compressing, or renaming it out is a read by another name.
pub(crate) const PROTECTED: RefusalToken = refusal("protected");

/// `refusedInBackground`: The tool runs only when a person asked for the turn, and Cmdr started this one.
pub(crate) const REFUSED_IN_BACKGROUND: RefusalToken = refusal("refusedInBackground");

/// `remoteNotConnected`: An eject: the remote isn't connected.
pub(crate) const REMOTE_NOT_CONNECTED: RefusalToken = refusal("remoteNotConnected");

/// `rowsChanged`: A row number came with an old `rowRevision`: the pane's rows changed since, so the number may be another file now, and nothing happened. Read `cmdr://state` again for the rows and their revision, or name the file.
pub(crate) const ROWS_CHANGED: RefusalToken = refusal("rowsChanged");

/// `rowsUnsettled`: The pane's rows wouldn't hold still (a folder that keeps changing, a re-sort, or a load that outlasted the call), so nobody can say which files its row numbers mean. Read `cmdr://state` and ask again.
pub(crate) const ROWS_UNSETTLED: RefusalToken = refusal("rowsUnsettled");

/// `scopeSpansVolumes`: A `search` scope names paths on more than one volume (`volumeIds`); a search covers one drive at a time.
pub(crate) const SCOPE_SPANS_VOLUMES: RefusalToken = refusal("scopeSpansVolumes").exits(WrongCommandLine);

/// `selection`: A rollback's item selection can't run (its detail says why).
pub(crate) const SELECTION: RefusalToken = refusal("selection");

/// `setByTheme`: The theme sets this setting.
pub(crate) const SET_BY_THEME: RefusalToken = refusal("setByTheme");

/// `settledMeanwhile` (from `queue` and `queue_move_locked`): The operation settled before the answer arrived.
pub(crate) const SETTLED_MEANWHILE: RefusalToken = refusal("settledMeanwhile");

/// `stale_answer`: `resolve_conflict`: the operation moved past that clash.
pub(crate) const STALE_ANSWER: RefusalToken = refusal("stale_answer");

/// `tabLimitReached`: `tab move`: the target pane is at its tab limit.
pub(crate) const TAB_LIMIT_REACHED: RefusalToken = refusal("tabLimitReached");

/// `tabNotFound`: `tab move`: the tab is gone.
pub(crate) const TAB_NOT_FOUND: RefusalToken = refusal("tabNotFound");

/// `tabPinned`: `tab move`: a pinned tab doesn't move.
pub(crate) const TAB_PINNED: RefusalToken = refusal("tabPinned");

/// `timedOut`: An eject: the volume didn't answer in time. It wasn't cancelled, so it may still land.
pub(crate) const TIMED_OUT_EJECT: RefusalToken = refusal("timedOut").exits(NobodyKnows);

/// `timed_out`: `unlock`: the password check ran out of time.
pub(crate) const TIMED_OUT: RefusalToken = refusal("timed_out");

/// `toolRenamed`: The tool has another name now, in `renamedTo`, and nothing ran. Call it by that one.
pub(crate) const TOOL_RENAMED: RefusalToken = refusal("toolRenamed").exits(Unreachable);

/// `tooMany`: A proposal has more renames than the cap.
pub(crate) const TOO_MANY: RefusalToken = refusal("tooMany");

/// `unavailable` (from the typed tools in `cmdr-agent-tools`): This host didn't supply what the tool reads; `seam` names it.
pub const UNAVAILABLE: RefusalToken = refusal("unavailable");

/// `unexpected`: An eject: something the OS didn't explain.
pub(crate) const UNEXPECTED: RefusalToken = refusal("unexpected");

/// `unknownOperation`: No operation with this id in the journal (rollback's engine spelling, which `operations_get` shares, riding `data.refusal` from both). `resolve_conflict`'s snake_case twin means "not live".
pub(crate) const UNKNOWN_OPERATION: RefusalToken = refusal("unknownOperation").exits(NotThere);

/// `unknownResource`: `read_resource` got a `cmdr://` URI it doesn't know.
pub(crate) const UNKNOWN_RESOURCE: RefusalToken = refusal("unknownResource");

/// `unknownSetting`: No setting has this id.
pub(crate) const UNKNOWN_SETTING: RefusalToken = refusal("unknownSetting");

/// `unknown_operation`: `resolve_conflict`: the id isn't a queued, running, or paused operation.
pub(crate) const UNKNOWN_OPERATION_NOT_LIVE: RefusalToken = refusal("unknown_operation");

/// `unmountRefused`: An eject: the unmount was refused.
pub(crate) const UNMOUNT_REFUSED: RefusalToken = refusal("unmountRefused");

/// `unreachable`: `unlock`: the archive couldn't be reached.
pub(crate) const UNREACHABLE: RefusalToken = refusal("unreachable");

/// `unknownTool`: No tool of this name for an outside client, on this OS and in this version. To a `cmdr <verb>`, this Cmdr is too old for it.
pub(crate) const UNKNOWN_TOOL: RefusalToken = refusal("unknownTool").exits(Unreachable);

/// `volumeNotFound`: No volume has this id or name (`select_volume`, with `availableVolumes`; an eject of one that's gone).
pub(crate) const VOLUME_NOT_FOUND: RefusalToken = refusal("volumeNotFound").exits(NotThere);

/// `volumeUnavailable`: A volume the rollback needs isn't connected.
pub(crate) const VOLUME_UNAVAILABLE: RefusalToken = refusal("volumeUnavailable");

/// `windowSilent`: The window didn't answer in time.
pub(crate) const WINDOW_SILENT: RefusalToken = refusal("windowSilent");

/// `destinationExists` (from `compress`): Something is already at the archive's path; an archive is never replaced, so nothing was written. `path` names it.
pub(crate) const DESTINATION_EXISTS: RefusalToken = refusal("destinationExists");

/// `mutationRefused` (from `rename`): The volume refused the rename; `error` is its typed reason.
pub(crate) const MUTATION_REFUSED: RefusalToken = refusal("mutationRefused");

/// `nameNotPlain` (from `rename` and `compress`): A name an agent chose isn't one plain, visible name (a separator, `..`, a control or invisible character); `why` says which rule it breaks.
pub(crate) const NAME_NOT_PLAIN: RefusalToken = refusal("nameNotPlain");

/// `notUndoable` (from `rename` and `compress`): Undo can't reverse all of it and nobody was asked (direct mode), so it doesn't run; `reversibility` says why.
pub(crate) const NOT_UNDOABLE: RefusalToken = refusal("notUndoable");

/// `restoreUnchecked` (from `operations_rollback`): The operation has too many entries to check where each would go back, so nothing happened; `operationId` names it. The user can roll it back in Cmdr.
pub(crate) const RESTORE_UNCHECKED: RefusalToken = refusal("restoreUnchecked");

/// `sourceChanged` (from `rename` and `compress`): A source isn't what it was when the write was planned (or when the person said yes), so nothing happened; `path` names it.
pub(crate) const SOURCE_CHANGED: RefusalToken = refusal("sourceChanged");

/// `alreadyExists` (from `create_folder`, `create_file`, and `rename`): Something already holds that name there (under another Unicode spelling too), or two renames would land on it; nothing was created or renamed.
pub(crate) const ALREADY_EXISTS: RefusalToken = refusal("alreadyExists");

/// `fileLocked` (from `create_folder` and `create_file`): macOS's user-immutable flag ("Locked" in Get Info) is set on the folder.
pub(crate) const FILE_LOCKED: RefusalToken = refusal("fileLocked");

/// `nameEmpty` (from `create_folder` and `create_file`): The name is blank, or only whitespace.
pub(crate) const NAME_EMPTY: RefusalToken = refusal("nameEmpty");

/// `nameNotAllowed` (from `create_folder`, `create_file`, and `rename`): The volume doesn't take the name (a `/`, a null byte, or a rule of its own); `reason` says which.
pub(crate) const NAME_NOT_ALLOWED: RefusalToken = refusal("nameNotAllowed");

/// `nothingTagged` (from `tag`): Every file was left alone, since none had existing tags Cmdr could read whole (`skipped` names them).
pub(crate) const NOTHING_TAGGED: RefusalToken = refusal("nothingTagged");

/// `parentNotFound` (from `create_folder` and `create_file`): The folder to create in isn't there any more.
pub(crate) const PARENT_NOT_FOUND: RefusalToken = refusal("parentNotFound").exits(NotThere);

/// `parentNotWritable` (from `create_folder` and `create_file`): The folder to create in refuses writes.
pub(crate) const PARENT_NOT_WRITABLE: RefusalToken = refusal("parentNotWritable");

/// `sipProtected` (from `create_folder` and `create_file`): System Integrity Protection owns the path; no permission grant unlocks it.
pub(crate) const SIP_PROTECTED: RefusalToken = refusal("sipProtected");

/// `sourceUnavailable` (from a transfer): A source couldn't be read when the write was planned; `path` names it and `state` says `gone` or `unreadable`.
pub(crate) const SOURCE_UNAVAILABLE: RefusalToken = refusal("sourceUnavailable").exits(NotThere);

/// `sourceUnchecked` (from a transfer): Nothing proved where a source is (a hung mount, no native spelling), so it failed closed.
pub(crate) const SOURCE_UNCHECKED: RefusalToken = refusal("sourceUnchecked");

/// `sourcesSpanVolumes` (from `tag` and a transfer): The paths are on more than one volume; `groups` names each group. One call is one operation and one undo, so send a call per volume.
pub(crate) const SOURCES_SPAN_VOLUMES: RefusalToken = refusal("sourcesSpanVolumes").exits(WrongCommandLine);

/// `stillRunning` (from `operations_rollback`): The operation hasn't finished, so there's nothing to take back yet; `operationId` names it, and `queue` cancel stops it first.
pub(crate) const STILL_RUNNING: RefusalToken = refusal("stillRunning");

/// `storageFull` (from `create_folder` and `create_file`): The volume is full.
pub(crate) const STORAGE_FULL: RefusalToken = refusal("storageFull");

/// `volumeUnreachable` (from `create_folder` and `create_file`): The volume went away or didn't answer (a share that dropped, a phone unplugged).
pub(crate) const VOLUME_UNREACHABLE: RefusalToken = refusal("volumeUnreachable");

/// `writeProtected` (from `create_folder`, `create_file`, a transfer, and the pane `create_folder_in_pane` / `create_file_in_pane`): The place takes no new entry from an agent: credentials, a browser profile, a message store, Cmdr's own data, or an autostart place (a launch agent, a shell's startup file, a repository's hooks); `kind` names which.
pub(crate) const WRITE_PROTECTED: RefusalToken = refusal("writeProtected");

/// `writeTargetUnchecked` (from `create_folder`, `create_file`, a transfer, and the pane `create_folder_in_pane` / `create_file_in_pane`): Nothing proved where the place is (a hung mount, no native spelling), so the write failed closed.
pub(crate) const WRITE_TARGET_UNCHECKED: RefusalToken = refusal("writeTargetUnchecked");

/// `archiveUnreadable` (from `extract_archive`): Cmdr couldn't read the archive (damaged, an unsupported format, or too large to open); nothing happened.
pub(crate) const ARCHIVE_UNREADABLE: RefusalToken = refusal("archiveUnreadable");

/// `emptyArchive` (from `extract_archive`): The archive, or the folder inside it, holds nothing to extract (an empty archive, or one whose every name was rejected as unsafe).
pub(crate) const EMPTY_ARCHIVE: RefusalToken = refusal("emptyArchive");

/// `encrypted` (from `extract_archive`): An entry (or the archive's own header) is password protected, and no agent supplies a password; tell the user to extract it in Cmdr.
pub(crate) const ENCRYPTED: RefusalToken = refusal("encrypted");

/// `looksLikeBomb` (from `extract_archive`): The archive's directory has a zip bomb's shape (`sign`: `ratio`, `entryRatio`, `nestedArchive`, or `overlap`; `declaredBytes` from `packedBytes`); `force: true` extracts it anyway, still stopping before the destination's free space runs out.
pub(crate) const LOOKS_LIKE_BOMB: RefusalToken = refusal("looksLikeBomb");

/// `notAFolder` (from `extract_archive`): The path is a file inside an archive; extract its folder, or copy the file out with `copy`.
pub(crate) const NOT_A_FOLDER: RefusalToken = refusal("notAFolder");

/// `notAnArchive` (from `extract_archive`): The path isn't an archive Cmdr opens, or a folder inside one; `copy` copies plain files.
pub(crate) const NOT_AN_ARCHIVE: RefusalToken = refusal("notAnArchive");

/// `tooLarge` (from `extract_archive`): The archive declares more bytes than one agent extract takes (`mostBytes`); extract a folder inside it, or ask the user to extract it in Cmdr.
pub(crate) const TOO_LARGE: RefusalToken = refusal("tooLarge");

/// `tooManyEntries` (from `extract_archive`): The archive holds more entries than one agent extract takes (`entries` found, `most` allowed); extract a folder inside it, or ask the user to extract it in Cmdr.
pub(crate) const TOO_MANY_ENTRIES: RefusalToken = refusal("tooManyEntries");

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
    REWRITES_SAME_FILE,
    ROWS_CHANGED,
    ROWS_UNSETTLED,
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
    TOOL_RENAMED,
    UNAVAILABLE,
    UNEXPECTED,
    UNKNOWN_OPERATION,
    UNKNOWN_RESOURCE,
    UNKNOWN_SETTING,
    UNKNOWN_TOOL,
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
