//! What a transfer refuses: the sensitive gate's answers, the held destination, and the engine's.
//! One enum every transfer-family tool shares (copy, move, and the tools after them), so a token
//! means one thing across them. Apart from `transfer.rs` so the gate's functions
//! (`gate.rs`) can name it without a cycle.

use cmdr_fs::validation::{PlainLeafRefusal, ValidationError};
use cmdr_operations::{LinkDoubt, MutationError, WriteOperationError};
use serde::Serialize;

use super::intent::ReversibilityView;
use super::place::Side;
use super::tag::SourceGroup;
use crate::ctx::Caution;
use crate::host::WriteTargetRefusal;
use crate::tool::WireRefusal;

/// Why a source can't be read for the plan.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SourceState {
    /// Nothing is at the path.
    Gone,
    /// Something may be there, but it didn't answer.
    Unreadable,
}

/// Why a name an agent chose isn't one plain, visible name.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum NameFault {
    /// Empty, or only whitespace.
    Empty,
    /// Starts or ends with whitespace, which reads exactly like the name without it.
    EdgeWhitespace,
    /// Holds a `/` or a `\`: it's a path, not one name.
    Separator,
    /// `.` or `..`.
    DotName,
    /// Longer than any filesystem keeps.
    TooLong,
    /// Holds a control character.
    Control,
    /// Holds a character that changes how the name reads without showing itself (a bidi
    /// override, a zero-width character).
    Invisible,
    /// Holds a code point Cmdr reserves to spell bytes no text can hold, which no typed name uses.
    Escape,
}

impl From<PlainLeafRefusal> for NameFault {
    fn from(refusal: PlainLeafRefusal) -> Self {
        match refusal {
            PlainLeafRefusal::Empty => Self::Empty,
            PlainLeafRefusal::EdgeWhitespace => Self::EdgeWhitespace,
            PlainLeafRefusal::Separator => Self::Separator,
            PlainLeafRefusal::DotName => Self::DotName,
            PlainLeafRefusal::TooLong { .. } => Self::TooLong,
            PlainLeafRefusal::Control(_) => Self::Control,
            PlainLeafRefusal::Invisible(_) => Self::Invisible,
        }
    }
}

/// What a transfer refuses, as tokens a model branches on.
#[derive(Serialize, Debug)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum TransferRefusal {
    /// The sources are on more than one volume. One call is one operation and one undo, so send a
    /// call per volume.
    SourcesSpanVolumes { groups: Vec<SourceGroup> },
    /// An item the write would act on is credentials, a browser's profile, a message store, or
    /// Cmdr's own data, or a link leads there. `side` says which end; `kind` says which kind.
    Protected {
        side: Side,
        path: String,
        kind: WriteTargetRefusal,
    },
    /// Nothing proves where an item is (a hung mount, a path with no native spelling), so it
    /// fails closed.
    SourceUnchecked { path: String },
    /// The place takes no new entry from an agent: credentials, Cmdr's own data, or an autostart
    /// place, where an entry runs later. `kind` names which.
    WriteProtected { path: String, kind: WriteTargetRefusal },
    /// Nothing proves where the place is (a hung mount, no native spelling), so the write fails
    /// closed.
    WriteTargetUnchecked { path: String },
    /// The destination isn't the place it was when the write was planned: a link was swapped in,
    /// or the folder was replaced. Nothing was written.
    DestinationChanged { path: String },
    /// A source couldn't be read when the write was planned.
    SourceUnavailable { path: String, state: SourceState },
    /// An item that would move holds Cmdr's own data under it (the operation history among it).
    /// No one's yes changes it.
    HoldsCmdrData { path: String },
    /// Nothing at `path` can go to the Trash: a network share, a phone, a server, or an archive has
    /// none, and Cmdr never deletes for good. Nothing happened.
    NoTrashHere { path: String },
    /// The write needs a person's yes, and nobody was asked (direct mode): protected ground rides
    /// along, or a folder merges into it. `cautions` says which.
    NeedsPerson { cautions: Vec<Caution> },
    /// A person was supposed to be asked and wasn't shown this: the ask found nothing to ask about
    /// (an end it couldn't place), and by the start every end places. Nothing was written; ask again.
    ChangedWhileAsking,
    /// The engine refused to start it. `error` is the engine's typed reason.
    EngineRefused { error: Box<WriteOperationError> },
    /// A new name isn't one plain, visible name: `why` says which rule it breaks. Nothing happened.
    NameNotPlain { name: String, why: NameFault },
    /// The volume doesn't take the new name (a rule of its own: a reserved name on a share, a `:`
    /// on an exFAT stick). `reason` says which.
    NameNotAllowed { reason: ValidationError },
    /// Something already holds that name (under another Unicode spelling too), or two renames
    /// would land on the same one. `name` is the new name.
    AlreadyExists { name: String },
    /// Something is already at the archive's path. Nothing was written; pick another name.
    DestinationExists { path: String },
    /// A source isn't what it was when the write was planned (or when the person said yes), so
    /// nothing happened. Look again.
    SourceChanged { path: String },
    /// The volume refused the rename. `error` is the engine's typed reason.
    MutationRefused { error: Box<MutationError> },
    /// Undo can't reverse all of this (`reversibility` says why), and nobody was asked (direct
    /// mode), so it doesn't run. A person's yes, with the verdict showing, would.
    NotUndoable { reversibility: ReversibilityView },
}

/// Why the engine wouldn't touch folders on a share that shows links as folders, and what the
/// person can do about it: going on is theirs to choose, ❌ never an agent's.
fn hidden_links_message(error: &WriteOperationError) -> Option<String> {
    let WriteOperationError::FoldersMayBeLinks {
        path,
        share,
        why,
        same_as,
        ..
    } = error
    else {
        return None;
    };
    if let (LinkDoubt::SameFolder, Some(other)) = (why, same_as) {
        return Some(format!(
            "{path} and '{other}' beside it are the same folder on the share '{share}': one is a link to the other, and \
             the server doesn't say which. Moving or removing one would take the files of both, so nothing happened. \
             Ask the user to do this from Cmdr, which lets them go on anyway, or on the server itself."
        ));
    }
    let reason = match why {
        LinkDoubt::SwitchedOffForShare => "its direct connection is switched off",
        LinkDoubt::SwitchedOffForAll => "direct connections are switched off for every share",
        LinkDoubt::ServerTooOld => "its server is too old to say",
        LinkDoubt::SameFolder => "it lists two folders as the same one",
        LinkDoubt::SignInNeeded => "Cmdr would need to sign in to its server first",
        LinkDoubt::NotReachable => "Cmdr couldn't connect to its server directly",
    };
    let way_out = if why.is_switched_off() {
        "Ask the user to turn on the direct connection for this share, then try again."
    } else {
        "Ask the user to do this from Cmdr, which lets them connect directly or go on anyway."
    };
    Some(format!(
        "On the share '{share}', a folder may be a link to another folder, and moving or removing it would take that \
         folder's files too. Only the server can tell, and {reason}, so nothing happened. {way_out}"
    ))
}

/// A link the engine left alone because the share's mount acts on what it leads to.
fn link_on_mount_message(link: &str, share: &str, why: LinkDoubt) -> String {
    let way_out = if why.is_switched_off() {
        "Ask the user to turn on the direct connection for this share, then try again."
    } else {
        "Ask the user to connect to this share directly in Cmdr, then try again."
    };
    format!(
        "{link} is a link on the share '{share}'. Without a direct connection, any change would reach the file or \
         folder it leads to, so nothing happened. {way_out}"
    )
}

/// A link no connection of Cmdr's can act on.
fn link_acts_on_target_message(link: &str) -> String {
    format!(
        "{link} is a link that only the server itself can change: anything Cmdr did to it would reach the file or folder \
         it leads to, so Cmdr left both alone. Ask the user to change or remove the link on the server itself."
    )
}

impl WireRefusal for TransferRefusal {
    fn message(&self) -> String {
        match self {
            Self::SourcesSpanVolumes { groups } => format!(
                "These paths are on {} volumes. One call moves items on one volume: send a call per group in groups.",
                groups.len()
            ),
            Self::Protected { side: Side::Source, .. } => "Cmdr keeps agents from copying, moving, compressing, or renaming credentials, Cmdr's own data, and the like: that would be reading them by another name. Nothing happened; `kind` says which. Tell the user.".into(),
            Self::Protected { side: Side::Destination, .. } => "That place is protected, so nothing happened. `kind` says which. Tell the user.".into(),
            Self::SourceUnchecked { path } => format!("Cmdr couldn't prove where {path} is, so it refused to touch it. Check that the volume answers, then retry."),
            Self::WriteProtected { .. } => "Cmdr keeps agents from putting things there: credentials, Cmdr's own data, and places a program starts from by itself are the user's to change. Nothing happened; `kind` says which. Tell the user.".into(),
            Self::WriteTargetUnchecked { path } => format!("Cmdr couldn't prove where {path} is, so it refused to write there. Check that the volume answers, then retry."),
            Self::DestinationChanged { path } => format!("{path} isn't the place it was when this was planned (a link was swapped in, or the folder was replaced), so nothing was written. Look again, and ask again if it still makes sense."),
            Self::SourceUnavailable { path, state: SourceState::Gone } => format!("{path} isn't there. Nothing happened."),
            Self::SourceUnavailable { path, state: SourceState::Unreadable } => format!("{path} didn't answer, so nothing happened."),
            Self::HoldsCmdrData { .. } => "That would move or remove Cmdr's own data (the operation history among it), which no agent does, whoever agrees. Nothing happened.".into(),
            Self::NoTrashHere { path } => format!("{path} is on a place with no Trash (a network share, a phone, a server, or inside an archive), and Cmdr never deletes for good, so nothing happened. Tell the user, who can delete it themselves."),
            Self::NeedsPerson { .. } => "This takes protected ground along or merges into it, so it needs the person's yes, and nobody was asked. Nothing happened. Ask the user to run it from Cmdr.".into(),
            Self::ChangedWhileAsking => "This changed since the question that should have come first (a volume came online), and nobody agreed to what it is now, so nothing happened. Try again.".into(),
            Self::EngineRefused { error } if let WriteOperationError::LinkOnMount { path, share, why, .. } = &**error => {
                link_on_mount_message(path, share, *why)
            }
            Self::EngineRefused { error } if let WriteOperationError::LinkActsOnTarget { path } = &**error => {
                link_acts_on_target_message(path)
            }
            Self::EngineRefused { error } => hidden_links_message(error)
                .unwrap_or_else(|| "Cmdr's engine refused to start it, so nothing happened. `error` says why.".into()),
            Self::NameNotPlain { name, .. } => format!("'{name}' isn't one plain, visible name (`why` says which rule it breaks), so nothing happened. Send one name, not a path."),
            Self::NameNotAllowed { .. } => "This volume doesn't take that name. `reason` says which rule it breaks. Nothing happened; send one name, not a path.".into(),
            Self::AlreadyExists { name } => format!("Something named '{name}' already exists there, or two renames would land on it. Nothing happened; pick another name."),
            Self::DestinationExists { path } => format!("Something already exists at {path}. Nothing was written; pick another archive name."),
            Self::SourceChanged { path } => format!("{path} changed after this was planned, so nothing happened. Look again, and ask again if it still makes sense."),
            Self::MutationRefused { error } if let MutationError::LinkOnMount { path, share, why } = &**error => {
                link_on_mount_message(path, share, *why)
            }
            Self::MutationRefused { .. } => "The volume refused the rename, so nothing happened. `error` says why.".into(),
            Self::NotUndoable { .. } => "Undo can't reverse all of this (`reversibility` says why), and it only runs with a person's yes. Nothing happened. Ask the user to run it from Cmdr.".into(),
        }
    }

    fn every_variant() -> Vec<Self> {
        vec![
            Self::SourcesSpanVolumes { groups: Vec::new() },
            Self::Protected {
                side: Side::Source,
                path: String::new(),
                kind: WriteTargetRefusal::Credentials,
            },
            Self::Protected {
                side: Side::Destination,
                path: String::new(),
                kind: WriteTargetRefusal::Credentials,
            },
            Self::SourceUnchecked { path: String::new() },
            Self::WriteProtected {
                path: String::new(),
                kind: WriteTargetRefusal::Autostart,
            },
            Self::WriteTargetUnchecked { path: String::new() },
            Self::DestinationChanged { path: String::new() },
            Self::SourceUnavailable {
                path: String::new(),
                state: SourceState::Gone,
            },
            Self::SourceUnavailable {
                path: String::new(),
                state: SourceState::Unreadable,
            },
            Self::HoldsCmdrData { path: String::new() },
            Self::NoTrashHere { path: String::new() },
            Self::NeedsPerson {
                cautions: vec![
                    Caution::HoldsProtected {
                        kinds: vec![WriteTargetRefusal::BrowserData],
                        path: String::new(),
                        inside: None,
                        more: 0,
                    },
                    Caution::LandsInProtected {
                        kinds: vec![WriteTargetRefusal::Autostart],
                        path: String::new(),
                        inside: None,
                        more: 0,
                    },
                ],
            },
            Self::ChangedWhileAsking,
            Self::EngineRefused {
                error: Box::new(WriteOperationError::SourceNotFound { path: String::new() }),
            },
            Self::NameNotPlain {
                name: String::new(),
                why: NameFault::Empty,
            },
            Self::NameNotAllowed {
                reason: ValidationError::Empty,
            },
            Self::AlreadyExists { name: String::new() },
            Self::DestinationExists { path: String::new() },
            Self::SourceChanged { path: String::new() },
            Self::MutationRefused {
                error: Box::new(MutationError::NameEmpty),
            },
            Self::NotUndoable {
                reversibility: ReversibilityView::Unknown { reason: "checkFailed" },
            },
        ]
    }
}
