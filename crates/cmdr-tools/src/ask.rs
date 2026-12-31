//! The one way a tool waits for a person: a question named in typed facts, shown in the main window,
//! answered by a click or by nobody.
//!
//! `execute_tool` runs [`gate`] ahead of a `Sensitive` tool's handler, driven by the table's `ask` plan,
//! so no handler reinvents this. A plan reads the present state and is run again after a yes: whatever
//! the person agreed to has to still be true, or the tool refuses `changedWhileAsking`.
//! Why it's shaped this way: `DETAILS.md` § The human gate.

use std::sync::Mutex;
use std::time::Duration;

use cmdr_agent_tools::{Caution, WriteIntent};
use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, Initiator, OpKind};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_specta::Event;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::actions::ToolError;
use super::refusal_tokens;
use cmdr_ui_state::dialog_state::SoftDialogTracker;

/// The soft dialog id in `SoftDialogTracker` and the frontend's `dialog-registry.ts`.
pub(crate) const TOOL_ASK_DIALOG: &str = "tool-ask";

/// How long a question waits for a person who may have walked away.
const ASK_EXPIRY: Duration = Duration::from_secs(5 * 60);

/// One side of a setting change, as the question shows it: the stored value, and what a person calls
/// it when Cmdr knows a different name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingValueFact {
    /// The value as stored, through [`fact_text`]: `""` when empty, the mask for a secret.
    pub raw: String,
    /// The friendly name, or `None` when the raw value is all Cmdr has (or is already the name).
    pub name: Option<SettingValueName>,
}

/// What a person calls a setting's value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SettingValueName {
    /// Ready to show: the registry's option label, or an app's name the way Finder shows it.
    Named { text: String },
    /// The text editor's `system` choice, which the frontend words in the person's language.
    SystemDefault,
}

/// What a question is about. Each arm is one sentence in `tool-ask-sentence.ts`, and every string in
/// here passes through [`fact_text`], since a filename or a setting value can be anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AskFacts {
    /// Open what's under the cursor in another app, or launch it.
    OpenFile {
        /// The exact path, so a handler can tell whether it's still what's under the cursor.
        path: String,
        /// The path as a person reads it.
        shown_path: String,
        name: String,
        /// A bundle is a directory that launches, so no app opens it: it runs.
        is_bundle: bool,
        /// The app that opens it, or `None` when nothing can tell.
        opener: Option<String>,
    },
    SetSetting {
        id: String,
        label: String,
        old_value: SettingValueFact,
        new_value: SettingValueFact,
    },
    Quit,
    Eject {
        // Cleaned for a person to read (`fact_text`), so it's text and no `VolumeId`.
        volume_id: String,
        name: String,
        /// The whole disk, with every volume on it, over the one volume.
        whole_disk: bool,
    },
    RemoveServer {
        host_id: String,
        name: String,
    },
    Indexing {
        action: IndexingAction,
        // Cleaned for a person to read (`fact_text`), so it's text and no `VolumeId`.
        volume_id: String,
        name: String,
    },
    /// A write by path that moves existing things: copy, move, trash, compress, rename.
    PathWrite {
        action: PathWriteAction,
        /// How many top-level items it acts on.
        item_count: u32,
        /// The first few items, each with the folder it sits in: the question lists them, so an
        /// injected second source can't hide behind "and one more".
        items: Vec<PathWriteItem>,
        /// The folder (or archive) it lands in, as a person reads the path. `None` for a trash or
        /// a rename, which land nowhere.
        shown_destination: Option<String>,
        /// That folder isn't there yet, so the write makes it: a mistyped one reads as any other.
        destination_is_new: bool,
        /// Where the destination really is, when that isn't the path it was named by (a link, or
        /// another spelling): the place the write would land.
        resolved_destination: Option<String>,
        /// The destination's volume, by the name a person knows.
        destination_volume: Option<String>,
        /// What a file whose name is already taken there gets.
        on_clash: PathWriteClash,
        /// Whether a folder meeting a folder of its name merges into it: a copy, and an agent's
        /// move between two volumes that aren't both local disks. Elsewhere an agent's move leaves
        /// such a folder where it is.
        folders_merge: bool,
        /// What the person must know before agreeing: ground that rides along or is merged into,
        /// each with the item it's about.
        cautions: Vec<PathWriteCautionNote>,
        /// What a move that copies (between two volumes, or in a bucket) will leave where it is,
        /// `None` when it takes everything. The person only has to know it: a yes doesn't change it.
        leaves_behind: Option<PathWriteLeavesBehind>,
        /// Whether undo can reverse all of it, as the engine says before it starts.
        undo: PathWriteUndo,
        /// What the person agrees to: the call RUNS from this (`CallCtx::agreed`), and its
        /// equality is what the re-check compares, destination identity and source fingerprints
        /// included. Never on the wire: the dialog sees the facts above, not the fingerprints.
        #[serde(skip)]
        #[specta(skip)]
        intent: Option<Box<WriteIntent>>,
    },
    /// A create or a tag an agent's grant doesn't let it do by itself: outside the places it was
    /// given, or beyond undo.
    LightWrite {
        action: LightWriteAction,
        /// How many files a tag is about; one for a create.
        item_count: u32,
        /// The new entry, or the first few files, each with the folder it sits in, as the agent
        /// wrote them.
        items: Vec<PathWriteItem>,
        /// The folder the first of them is really in, when a link leads somewhere else than its path says.
        leads_to: Option<String>,
        /// What undo can do, or `None` while nothing was looked at: a place outside the grant is
        /// checked only after a person says yes.
        undo: Option<PathWriteUndo>,
        /// The places the yes is about, exactly, for the re-check. Never on the wire.
        #[serde(skip)]
        #[specta(skip)]
        places: Vec<String>,
    },
    /// Renaming a Finder tag on every file of the disk (`tag` `rename`, scope `spotlight`). The
    /// folder scopes never ask: they only reach what a person has open.
    TagRename {
        /// The tag's current name, through `fact_text`.
        from: String,
        /// What it becomes, through `fact_text`.
        to: String,
    },
    /// Taking a finished operation back (`operations_rollback`). The words come from the journal's
    /// own summary of the operation, so the question says what it did in the log's terms.
    Rollback {
        /// The operation the yes covers: the call runs only for this id.
        operation_id: String,
        /// What it did. Not `kind`: that is the tag.
        op_kind: OpKind,
        archive_subkind: Option<ArchiveSubkind>,
        /// The file it's about, for an edit alone.
        edited_file: Option<String>,
        /// Who the journal credits with starting it.
        started_by: Initiator,
        /// How many items it planned, or did once it finished.
        item_count: u64,
        /// How many it finished, and how it ended: with `item_count`, what the history view says
        /// ("Copied 2 items, then canceled (3 planned)"), so the person agrees to what happened.
        items_done: u64,
        /// How many it left out, where the history knows (`OperationRow::items_skipped`).
        items_skipped: Option<u64>,
        /// How many of those an earlier run of the job had brought (`OperationRow::items_brought_before`).
        items_brought_before: u64,
        execution_status: ExecutionStatus,
        /// Part of it came back before, so this run picks up the rest.
        rest: bool,
        /// Protected ground a restore would land in: what a yes to this question names.
        cautions: Vec<PathWriteCautionNote>,
        /// The same cautions as the call's yes covers them. Never on the wire.
        #[serde(skip)]
        #[specta(skip)]
        agreed: Vec<Caution>,
    },
}

/// What a path write does, as a question names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PathWriteAction {
    Copy,
    Move,
    Trash,
    Compress,
    Rename,
}

/// What a light write does, as a question names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LightWriteAction {
    CreateFolder,
    CreateFile,
    Tag,
}

/// One item a path write acts on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathWriteItem {
    /// Its own name.
    pub name: String,
    /// The folder it sits in, as a person reads the path.
    pub folder: String,
    /// What a rename calls it: the new name, shown beside the old one. `None` for any other write.
    pub new_name: Option<String>,
}

/// Something about a path write that a person has to agree to knowingly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PathWriteCaution {
    /// An item that moves holds private data under it (browser profiles, mail, keys).
    HoldsPrivateData,
    /// An item that moves holds a place programs start from by themselves.
    HoldsAutostart,
    /// A folder lands where it merges into private data.
    LandsInPrivateData,
    /// A folder lands where it merges into a place programs start from by themselves.
    LandsInAutostart,
}

/// One caution, and the item it's about, so the question can say WHICH.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathWriteCautionNote {
    pub why: PathWriteCaution,
    /// The item, as a person reads the path: the source the person named, or the existing place
    /// a folder lands in.
    pub path: String,
    /// The first protected entry a move found inside it (or landing there), when the engine's walk
    /// found one: the question says which.
    pub inside: Option<String>,
    /// How many more entries the walk found there.
    pub more: u32,
}

/// What a move leaves in its old place whoever agrees: private data, links, and what would start by
/// itself where it lands. One with nothing to say is `None` on the question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathWriteLeavesBehind {
    /// The first entry that stays, as a person reads the path. `None` when Cmdr found none before
    /// it had to stop looking.
    pub first: Option<String>,
    /// How many more entries it found that stay.
    pub more: u32,
    /// There was too much to look through, or a folder couldn't be read, so others may stay too.
    pub may_be_more: bool,
}

/// What a file whose name is already taken at the destination gets. Folders of the same name
/// merge under both answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PathWriteClash {
    /// The item stays where it is.
    Skip,
    /// It lands under a free " (1)" name.
    KeepBoth,
}

/// Whether undo can reverse a write, as the question tells the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PathWriteUndo {
    /// Everything it does can be undone.
    Yes,
    /// Part of what it does can't be undone.
    No,
    /// The engine can't tell before it starts.
    Unknown,
}

/// What the `indexing` tool can do to a volume's index, as a question names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum IndexingAction {
    Enable,
    Disable,
    Rescan,
    Forget,
}

/// `tool-ask-requested`: a question for the main window to show.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ToolAskRequested {
    pub request_id: String,
    pub facts: AskFacts,
    pub started_by: Initiator,
}

/// `tool-ask-dismissed`: nobody's waiting on this question any more, so it comes down.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ToolAskDismissed {
    pub request_id: String,
}

/// What the dialog answers through `answer_tool_ask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ToolAskResponse {
    Allowed,
    Declined,
    /// Another modal got there first, so the question never went up.
    Blocked {
        dialog: String,
    },
    /// The dialog went away without an answer: a reload, an error boundary, a hot swap.
    Gone,
}

/// What came of asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AskAnswer {
    Allowed,
    Declined,
    /// Nobody answered in time.
    Expired,
    /// The turn's Stop, or the client went away.
    Cancelled,
    /// There's no window to ask in, or it went away.
    NoWindow,
    /// A dialog is up, so no question can go over it. Names the dialog.
    Blocked(String),
}

/// What a `Sensitive` tool's table entry says about one call, from the present state.
#[derive(Debug)]
pub enum AskPlan {
    /// Nothing here needs a person (a folder under the cursor, a setting marked ask-free).
    NoAsk,
    Ask(AskFacts),
    Refuse(ToolError),
}

/// The one question open right now, if any.
#[derive(Default)]
pub struct ToolAskRegistry {
    pending: Mutex<Option<Pending>>,
}

struct Pending {
    request_id: String,
    answer: oneshot::Sender<ToolAskResponse>,
}

impl ToolAskRegistry {
    /// Holds the one slot for this request, or `None` while another question has it.
    fn begin(&self, request_id: &str) -> Option<oneshot::Receiver<ToolAskResponse>> {
        let mut pending = self.lock();
        if pending.is_some() {
            return None;
        }
        let (answer, receiver) = oneshot::channel();
        *pending = Some(Pending {
            request_id: request_id.to_string(),
            answer,
        });
        Some(receiver)
    }

    /// Answers this request, if it's still the open one. A late click on a question that already
    /// came down names an old id, and lands nowhere.
    pub fn answer(&self, request_id: &str, response: ToolAskResponse) {
        let mut pending = self.lock();
        if pending.as_ref().is_some_and(|open| open.request_id == request_id)
            && let Some(open) = pending.take()
        {
            let _ = open.answer.send(response);
        }
    }

    /// Answers whichever question is open, for what doesn't hold its id. Whether one was.
    pub(crate) fn answer_open(&self, response: ToolAskResponse) -> bool {
        let Some(open) = self.lock().take() else {
            return false;
        };
        open.answer.send(response).is_ok()
    }

    fn forget(&self, request_id: &str) {
        let mut pending = self.lock();
        if pending.as_ref().is_some_and(|open| open.request_id == request_id) {
            *pending = None;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The dialog's answer.
pub fn answer<R: Runtime>(app: &AppHandle<R>, request_id: &str, response: ToolAskResponse) {
    if let Some(registry) = app.try_state::<ToolAskRegistry>() {
        registry.answer(request_id, response);
    }
}

/// A reloaded window can't answer what the old one showed, and nothing else would wake the wait.
pub fn window_reloaded<R: Runtime>(app: &AppHandle<R>) {
    // The app's cell on what a reload does reads this line, in the order it came.
    #[cfg(any(test, feature = "testing"))]
    log::info!(target: "test::effect", "questions answered");
    if let Some(registry) = app.try_state::<ToolAskRegistry>() {
        registry.answer_open(ToolAskResponse::Gone);
    }
}

/// Takes the question down and frees the slot however the wait ends, a dropped future included.
struct Asked<'a, R: Runtime> {
    app: &'a AppHandle<R>,
    registry: &'a ToolAskRegistry,
    request_id: &'a str,
}

impl<R: Runtime> Drop for Asked<'_, R> {
    fn drop(&mut self) {
        self.registry.forget(self.request_id);
        let dismissed = ToolAskDismissed {
            request_id: self.request_id.to_string(),
        };
        // Off the specta helper, which panics when events aren't mounted, and this is a destructor.
        if let Err(error) = self.app.emit_to("main", ToolAskDismissed::NAME, dismissed) {
            log::warn!(target: "tools::ask", "Couldn't take a question down: {error}");
        }
    }
}

/// Puts `facts` in front of the person and waits for an answer, `cancel`, or the expiry.
pub(crate) async fn ask<R: Runtime>(
    app: &AppHandle<R>,
    facts: AskFacts,
    started_by: Initiator,
    cancel: &CancellationToken,
) -> AskAnswer {
    ask_within(app, facts, started_by, cancel, ASK_EXPIRY).await
}

async fn ask_within<R: Runtime>(
    app: &AppHandle<R>,
    facts: AskFacts,
    started_by: Initiator,
    cancel: &CancellationToken,
    expiry: Duration,
) -> AskAnswer {
    let (Some(_), Some(registry), Some(dialogs)) = (
        app.get_webview_window("main"),
        app.try_state::<ToolAskRegistry>(),
        app.try_state::<SoftDialogTracker>(),
    ) else {
        return AskAnswer::NoWindow;
    };
    // Right after launch the window is there before its frontend is, and nothing would show the
    // question until it mounted (#1204).
    if !dialogs.frontend_registered() {
        return AskAnswer::NoWindow;
    }
    if let Some(blocking) = dialogs.blocking_dialog() {
        return AskAnswer::Blocked(blocking);
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    let Some(answer) = registry.begin(&request_id) else {
        return AskAnswer::Blocked(TOOL_ASK_DIALOG.to_string());
    };
    let _asked = Asked {
        app,
        registry: registry.inner(),
        request_id: &request_id,
    };
    let requested = ToolAskRequested {
        request_id: request_id.clone(),
        facts,
        started_by,
    };
    if app.emit_to("main", ToolAskRequested::NAME, requested).is_err() {
        return AskAnswer::NoWindow;
    }
    // The caller's reply can't say this until the wait ends, so the log does, for whoever is
    // wondering whether a long call hung.
    log::info!(
        target: "tools::ask",
        "A question is up in the main window, waiting up to {}s for a person to answer",
        expiry.as_secs()
    );
    tokio::select! {
        biased;
        answer = answer => match answer {
            Ok(ToolAskResponse::Allowed) => AskAnswer::Allowed,
            Ok(ToolAskResponse::Declined) => AskAnswer::Declined,
            Ok(ToolAskResponse::Blocked { dialog }) => AskAnswer::Blocked(dialog),
            Ok(ToolAskResponse::Gone) | Err(_) => AskAnswer::NoWindow,
        },
        () = cancel.cancelled() => AskAnswer::Cancelled,
        () = tokio::time::sleep(expiry) => AskAnswer::Expired,
    }
}

impl AskFacts {
    /// Whether the second look, after the yes, found what the question said. What a move leaves
    /// behind is looked for within a limit (`Operations::a_move_leaves_behind`), so two looks at the
    /// same big folder can end at different places: when either ended early, that part isn't
    /// compared. Nothing rides on it: the move leaves such entries whoever agreed to what.
    fn still_describes(&self, now: &Self) -> bool {
        let (
            Self::PathWrite {
                leaves_behind: shown,
                intent: Some(agreed),
                ..
            },
            Self::PathWrite {
                intent: Some(planned), ..
            },
        ) = (self, now)
        else {
            return self == now;
        };
        let looked_everywhere = |intent: &WriteIntent| intent.leaves_behind.as_ref().is_none_or(|left| left.complete);
        // Only two looks at the same kind of move compare: one that turned into a rename is news.
        let both_looked = agreed.leaves_behind.is_some() == planned.leaves_behind.is_some();
        if !both_looked || (looked_everywhere(agreed) && looked_everywhere(planned)) {
            return self == now;
        }
        let mut now = now.clone();
        if let Self::PathWrite {
            leaves_behind,
            intent: Some(planned),
            ..
        } = &mut now
        {
            leaves_behind.clone_from(shown);
            planned.leaves_behind.clone_from(&agreed.leaves_behind);
        }
        *self == now
    }
}

/// Runs a tool's plan and, when it says so, the question, before the handler sees the call. Answers
/// with the facts a person agreed to, or `None` when nobody was asked. Runs only on `admit`'s `Ask`, so
/// direct mode never reaches it.
pub(crate) async fn gate<R, Plan, Planned>(
    app: &AppHandle<R>,
    started_by: Initiator,
    cancel: &CancellationToken,
    plan: Plan,
) -> Result<Option<AskFacts>, ToolError>
where
    R: Runtime,
    Plan: Fn() -> Planned,
    Planned: Future<Output = AskPlan>,
{
    let facts = match plan().await {
        AskPlan::NoAsk => return Ok(None),
        AskPlan::Refuse(refusal) => return Err(refusal),
        AskPlan::Ask(facts) => facts,
    };
    let answer = ask(app, facts.clone(), started_by, cancel).await;
    log::info!(target: "tools::ask", "A question ended: {answer:?}");
    if answer != AskAnswer::Allowed {
        return Err(refusal_for(answer));
    }
    match plan().await {
        AskPlan::Ask(now) if facts.still_describes(&now) => Ok(Some(facts)),
        AskPlan::Refuse(refusal) => Err(refusal),
        AskPlan::Ask(_) | AskPlan::NoAsk => Err(changed_while_asking()),
    }
}

/// What a tool that needs the main window answers while Cmdr runs with none (background mode,
/// `background`): the same typed `noWindow` refusal a question gets, since nothing
/// reached a window either way. `cmdr://state`'s `window:` line says the same up front.
pub(crate) fn no_window() -> ToolError {
    ToolError::refused(
        refusal_tokens::NO_WINDOW,
        "Cmdr is running with no window open, so nothing happened. Tools that act on a path still work; this one needs the window, which a person opens from Cmdr's menu bar item.",
    )
}

/// What a tool answers when the person's yes no longer describes what's there.
pub(crate) fn changed_while_asking() -> ToolError {
    ToolError::refused(
        refusal_tokens::CHANGED_WHILE_ASKING,
        "That changed while the person was deciding, so nothing happened. Look again, and ask again if it still makes sense.",
    )
}

/// The typed result for every answer but a yes. A decline counts as a problem, so the repeat breaker
/// stops a model asking again within a turn.
pub(super) fn refusal_for(answer: AskAnswer) -> ToolError {
    let (refusal, message) = match answer {
        AskAnswer::Declined => (refusal_tokens::DECLINED, "The person said no, so nothing happened."),
        AskAnswer::Expired => (
            refusal_tokens::EXPIRED,
            "Nobody answered the question in time, so nothing happened.",
        ),
        AskAnswer::Cancelled => (
            refusal_tokens::CANCELLED,
            "Stopped before the person answered, so nothing happened.",
        ),
        AskAnswer::NoWindow | AskAnswer::Allowed => (
            refusal_tokens::NO_WINDOW,
            "Cmdr has no window to ask in right now, so nothing happened.",
        ),
        AskAnswer::Blocked(dialog) => {
            return ToolError::refused(
                refusal_tokens::DIALOG_OPEN,
                format!("The {dialog} dialog is open, so nothing can ask a question over it. Nothing happened."),
            )
            .fact("blockingDialog", dialog);
        }
    };
    ToolError::refused(refusal, message)
}

/// Text from outside Cmdr's own words, made safe to show: plain, bounded, and reading as what it is.
/// It's `cmdr_about::text::model_text`, the one rule for text someone else wrote: control,
/// bidirectional-override, and invisible characters go (`cod\u{202E}fdp.command` would show a person a
/// PDF, and a zero-width mark makes one name look like another), an emoji keeps its glue, and the
/// middle goes past `cmdr_about::text::MAX_ITEM_TEXT_CHARS` (400), since a name's end (its extension)
/// says what it does. The dialog renders text nodes only, so markup is inert either way.
pub(crate) fn fact_text(text: &str) -> String {
    cmdr_about::text::model_text(text)
}

#[cfg(test)]
#[path = "ask_tests.rs"]
mod tests;
