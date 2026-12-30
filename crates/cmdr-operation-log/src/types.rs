//! The typed vocabulary of the operation log: the enums that classify an
//! operation and its items, and their stable DB tokens.
//!
//! Every classification field the journal stores or crosses a boundary with
//! (`kind`, `initiator`, `execution_status`, `rollback_state`,
//! `not_rollbackable_reason`, per-item `outcome`, `entry_type`, `row_role`,
//! `search_coverage`, `search_coverage_reason`, the `archive_edit` subkind) is a
//! typed enum here, never a substring branch. Each
//! carries a compact, stable, human-readable **token** stored as TEXT in the DB.
//!
//! The tokens are a serialization contract, not a display string: they stay
//! `sqlite3`-inspectable and are the ONE place enum ↔ storage mapping lives.
//! Renaming a token is a schema change (needs a migration to rewrite stored
//! rows); renaming a *variant* is free. Tokens are lowercase snake_case so a DB
//! browser reads them plainly.
//!
//! `from_token` returns `None` on an unknown value — a row written by a newer
//! schema, or genuine corruption. Readers turn that into a typed store error
//! rather than guessing.

/// A macro to declare a token-backed enum once: the variants, their stable DB
/// tokens, `as_token`, and `from_token`. Keeps the two directions in lockstep so
/// they can't drift.
macro_rules! token_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $token:literal ),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, specta::Type)]
        // Any variant, for the Kani proofs (`rollback/proofs.rs`).
        #[cfg_attr(kani, derive(kani::Arbitrary))]
        // The serde/specta wire form (camelCase, for IPC + `bindings.ts`) is
        // SEPARATE from the DB `as_token` (stable snake_case). Callers cross IPC
        // as this typed enum, never a string; the store
        // reads/writes via the tokens below.
        #[serde(rename_all = "camelCase")]
        #[allow(missing_docs, reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship")]
        $vis enum $name { $( $(#[$vmeta])* $variant ),+ }

        impl $name {
            /// Every variant, so a test over them can't leave a new one out.
            #[cfg(test)]
            pub(crate) const ALL: &[Self] = &[ $( $name::$variant ),+ ];

            /// The stable DB token for this variant.
            pub fn as_token(self) -> &'static str {
                match self { $( $name::$variant => $token ),+ }
            }

            /// Parse a stored token back to the variant, or `None` if unknown.
            pub fn from_token(token: &str) -> Option<Self> {
                match token { $( $token => Some($name::$variant), )+ _ => None }
            }
        }
    };
}

mod not_transferred;
pub use not_transferred::{LoggedNotSureItem, LoggedNotTransferred, LoggedNotTransferredItem, NotTransferredReason};

token_enum! {
    /// The durable operation taxonomy. It is deliberately coarser than the live
    /// `WriteOperationType`: compress and zip edit have distinct progress
    /// identities but share `ArchiveEdit` here and are distinguished by
    /// [`ArchiveSubkind`].
    pub enum OpKind {
        Copy => "copy",
        Move => "move",
        Delete => "delete",
        Trash => "trash",
        Rename => "rename",
        CreateFolder => "create_folder",
        CreateFile => "create_file",
        ArchiveEdit => "archive_edit",
        /// Finder color tags changed on a set of files. Each row carries the file's
        /// tag value before and after, so the undo writes the prior one back.
        Tag => "tag",
        /// Attributes changed on a set of items (mode, macOS Locked and Hidden, DOS
        /// attributes). Each row carries the item's values before and the ones the write
        /// left, so the undo writes the prior ones back.
        Attributes => "attributes",
        /// A file on a server edited in the person's own app. One operation per editing SESSION,
        /// however many saves it uploaded: its one row says how the last landed save left the
        /// file, and the undo puts the version kept from before the session back.
        Edit => "edit",
    }
}

token_enum! {
    /// The `archive_edit` subkind, supplied by the capturing driver (compress vs
    /// zip-inner edit). Stored only when `kind = ArchiveEdit`; the live operation
    /// may carry the more specific `WriteOperationType::Compress`.
    pub enum ArchiveSubkind {
        Compress => "compress",
        Edit => "edit",
        Extract => "extract",
    }
}

token_enum! {
    /// Who initiated the operation. `AgentEdited` is mixed provenance: the
    /// in-app agent proposed the batch and the user retyped at least one name while reviewing
    /// it, so crediting the agent alone would be a lie about who chose those names.
    pub enum Initiator {
        User => "user",
        AiClient => "ai_client",
        Agent => "agent",
        AgentEdited => "agent_edited",
    }
}

impl Initiator {
    /// Who a proposal's operation credits once a person reviewed it: `self` is who proposed,
    /// `edited` whether the plan the person started differs from the plan proposed. The in-app
    /// agent's proposal that the person changed is [`Self::AgentEdited`]. An outside client's
    /// stays [`Self::AiClient`] (the log has no mixed variant for a client, and crediting
    /// Ask Cmdr for a client's proposal would misname who proposed it), and a person's own plan
    /// is theirs however it changed.
    pub fn after_review(self, edited: bool) -> Self {
        match self {
            Self::Agent if edited => Self::AgentEdited,
            other => other,
        }
    }
}

token_enum! {
    /// The operation's lifecycle axis, mirrored from the manager's
    /// `LifecycleStatus`. Independent of [`RollbackState`].
    pub enum ExecutionStatus {
        Queued => "queued",
        Running => "running",
        Done => "done",
        /// It went through all it was asked, and left out what it couldn't transfer: never a done one.
        /// Stored only with the mark that makes an older version refuse the log
        /// (`store/migrations.rs`, `HOLDS_A_PARTLY_DONE`).
        PartlyDone => "partly_done",
        Failed => "failed",
        Canceled => "canceled",
    }
}

token_enum! {
    /// Whether and how the operation can be / has been reversed. Independent
    /// of [`ExecutionStatus`]. `RollingBack` is the transient in-flight guard
    /// (rollback); a fresh op sits at `NotRollbackable` until finalize proves otherwise.
    pub enum RollbackState {
        NotRollbackable => "not_rollbackable",
        Rollbackable => "rollbackable",
        RollingBack => "rolling_back",
        RolledBack => "rolled_back",
        PartiallyRolledBack => "partially_rolled_back",
    }
}

token_enum! {
    /// Why an operation is not rollbackable, set alongside
    /// `RollbackState::NotRollbackable`. A nullable column: `None` when the
    /// op is rollbackable. Cross-volume disconnection is NOT here — that's
    /// computed at rollback time from mount state, never stored.
    pub enum NotRollbackableReason {
        /// A copy/move overwrote existing files; the originals are gone.
        Overwrote => "overwrote",
        /// A permanent delete can't be restored.
        PermanentDelete => "permanent_delete",
        /// A compress overwrote a prior archive; the prior bytes aren't retained.
        ArchiveOverwrite => "archive_overwrite",
        /// Zip-inner editing rollback isn't supported yet (v1).
        ZipEditUnsupported => "zip_edit_unsupported",
        /// A `rollback_unit` row was dropped/errored, so the journal is an
        /// incomplete record of what to reverse (the completeness downgrade).
        JournalIncomplete => "journal_incomplete",
        /// A move merged a source folder into a folder that already existed, so
        /// the one directory row names a destination holding files the operation
        /// never touched. Renaming it back would carry those files away with it.
        DirectoryMerge => "directory_merge",
        /// A cross-FS move resolved a conflict at the FINAL destination, after
        /// its rows were already journaled against the staging area — so the
        /// recorded destinations aren't where the files landed.
        StagedConflictResolved => "staged_conflict_resolved",
        /// A trash whose in-trash location the OS didn't report (Linux's XDG
        /// trash when the layout doesn't show it unambiguously), so there's
        /// nowhere recorded to restore it from.
        TrashLocationUnknown => "trash_location_unknown",
        /// Windows reported a recycle as done and named no Recycle Bin item, so what
        /// it took may be deleted for good. An answer of its own, apart from
        /// `TrashLocationUnknown`, whose items are surely in the trash.
        MayBeDeletedForGood => "may_be_deleted_for_good",
        /// No row of it awaits an undo: it was stopped or refused before anything landed, or
        /// everything it was asked to do was left out.
        NothingToUndo => "nothing_to_undo",
        /// An edit whose original was over the size limit for keeping one, so there's nothing to
        /// put back.
        OriginalTooBig => "original_too_big",
        /// An edit made while keeping originals was switched off.
        OriginalsOff => "originals_off",
        /// An edit whose original was kept, and isn't any more: its time was up, or the OS
        /// cleared its temp folder.
        OriginalNoLongerKept => "original_no_longer_kept",
    }
}

impl NotRollbackableReason {
    /// What the `not_rollbackable_reason` column holds for it. ❗ `NothingToUndo` is stored as no reason, ❌ never by its token:
    /// version 0.66 has the same schema, so it opens this log, and a token it doesn't know fails its whole
    /// History. [`Self::as_read`] tells it from an operation that has none yet.
    pub(crate) fn stored(self) -> Option<&'static str> {
        (self != Self::NothingToUndo).then(|| self.as_token())
    }

    /// The reason a row stands for: `stored` is what its column holds, and an operation of its own (❌ not
    /// an undo) that has `ended`, can't be undone, and names no reason had nothing to undo. Any other
    /// ending names one.
    pub(crate) fn as_read(stored: Option<Self>, state: RollbackState, ended: bool, is_undo: bool) -> Option<Self> {
        let nothing = state == RollbackState::NotRollbackable && ended && !is_undo;
        stored.or(nothing.then_some(Self::NothingToUndo))
    }
}

token_enum! {
    /// Whether the journal holds every leaf of the operation (search honesty).
    /// `Full` requires the drive index to have been present AND
    /// current for the whole subtree.
    pub enum SearchCoverage {
        Full => "full",
        TopLevelOnly => "top_level_only",
    }
}

token_enum! {
    /// Why coverage is only `TopLevelOnly`, set when `search_coverage =
    /// top_level_only`. Kept distinct so the future agent can tell a
    /// too-big-to-index subtree from a stale index.
    pub enum SearchCoverageReason {
        /// The subtree exceeded the per-op `search_only` leaf cap.
        Capped => "capped",
        /// No drive index covered the subtree.
        IndexAbsent => "index_absent",
        /// The index covered the subtree but wasn't current.
        IndexStale => "index_stale",
        /// The volume's index phase wasn't `Live`.
        VolumeNotLive => "volume_not_live",
        /// A `search_only` leaf row was dropped/errored (the completeness downgrade).
        SearchRowIncomplete => "search_row_incomplete",
        /// A crash interrupted the operation, so rows it never got to write are
        /// missing (the next launch ended it).
        Interrupted => "interrupted",
    }
}

token_enum! {
    /// Whether an item row is a file or a directory. Directories the op created
    /// are first-class rows so a `seq DESC` rollback removes files before the
    /// dirs that held them.
    pub enum EntryType {
        File => "file",
        Dir => "dir",
    }
}

token_enum! {
    /// An item row's role. `RollbackUnit` rows are the reversal
    /// units and are also searchable; `SearchOnly` rows exist purely so leaf
    /// search hits inside a top-level move/trash unit, and are never reversed.
    pub enum RowRole {
        RollbackUnit => "rollback_unit",
        SearchOnly => "search_only",
    }
}

token_enum! {
    /// The per-item outcome. A canceled/failed op keeps `Done` rows for what it
    /// reached — exactly what a rollback needs.
    pub enum ItemOutcome {
        Done => "done",
        Skipped => "skipped",
        Failed => "failed",
        RolledBack => "rolled_back",
        // Recorded before the item's metadata write, and nothing said since whether it landed: a
        // crash, or a volume that left in the middle of it. Never something that happened, so every
        // read but the undo's leaves it out (`ItemOutcome::is_history`), and it can't cross a wire.
        // `DETAILS.md` § "A metadata write is recorded before it happens".
        #[serde(skip)]
        #[specta(skip)]
        Pending => "pending",
    }
}

impl ItemOutcome {
    /// Whether a row with this outcome says what became of its item, so a person or an agent may
    /// see it.
    pub(crate) fn is_history(self) -> bool {
        match self {
            Self::Done | Self::Skipped | Self::Failed | Self::RolledBack => true,
            Self::Pending => false,
        }
    }
}

token_enum! {
    /// Why a rollback left one item alone rather than reversing it — the rollback
    /// engine's per-item verdict, and the vocabulary of the nullable
    /// `operation_items.rollback_skip_reason` column.
    ///
    /// It is also the vocabulary the IN-FLIGHT reversals speak — the one a cancel
    /// runs over a transfer's own ledger (`cmdr_operations::reversal`),
    /// which reports its verdicts on the `write-cancelled` event rather than storing
    /// them. ❌ Don't add a parallel enum for those; the two reversals answer the same
    /// question and a user shouldn't meet two vocabularies for it.
    ///
    /// Stored ONLY by the rollback engine, ONLY on the original op's item rows, and
    /// ONLY alongside [`ItemOutcome::Skipped`]. Everything else reads NULL, which means
    /// "reason not recorded" and never a default: a pre-v2 row, a mutation path that
    /// recorded its own `Skipped` outcome, and the inverse op's mirror rows all have no
    /// rollback verdict to report. `AlreadyGone` counts as reversed (the desired end
    /// state already holds), so it lands `RolledBack`; it's stored only while a batch
    /// rename's rotation is being undone, so only a quit in there leaves one.
    ///
    /// WHICH variant is stored is reporting fidelity: none may change whether an item is
    /// skipped, retried, or forced. (On a batch rename's rows, `AlreadyGone` and `Vanished`
    /// also tell the next undo that whatever is at the new name isn't this row's item.)
    /// That a reason is stored at all is load-bearing: it tells a row a rollback held back
    /// (which "Roll back the rest" retries) from the operation's own skip
    /// (`RollbackUnit::awaits_reversal`).
    pub enum SkipReason {
        /// A precondition field couldn't be verified (a recorded snapshot field whose
        /// live counterpart is absent, or no snapshot field at all) — fail safe, never
        /// operate on an unprovable file.
        UnverifiablePrecondition => "unverifiable_precondition",
        /// The item changed since the op (size/mtime drift) — never touch a changed file.
        Drift => "drift",
        /// The restore target is occupied by a DIFFERENT entry — the pinned
        /// non-destructive policy skips rather than overwrite.
        RestoreTargetOccupied => "restore_target_occupied",
        /// A directory the undo would remove isn't empty (a file was added since) — the
        /// create-folder / copied-dir recheck.
        DirNotEmpty => "dir_not_empty",
        /// The thing to reverse is already gone and the desired end state already holds
        /// (a copy already removed, an item already restored), so this is an idempotent
        /// no-op success.
        AlreadyGone => "already_gone",
        /// The item is gone from where the operation left it AND absent from where it came
        /// from (the trash was emptied, or it was deleted or moved away since): there's
        /// nothing to put back. A real skip, unlike `AlreadyGone`, because the end state the
        /// undo wanted (the item home again) does NOT hold.
        Vanished => "vanished",
        /// Undoing a copy would delete the only copy left: its original is gone from
        /// where it was copied from, or is no longer the file that was copied (its
        /// size changed). Undoing a compress says it too, when any original the archive
        /// packed is gone or changed (its size or date). Removing either is permanent, so
        /// it stays.
        OriginalGone => "original_gone",
        /// A backend error prevented reversing this item.
        Failed => "failed",
        /// The item was verified as this operation's own, but it wears a lock this
        /// process can't clear (`schg`, which only root can), so it can't be removed.
        /// A user flag or an ACL the copy carried over is cleared, never reported here.
        /// A local move's counts and `source_item_done` carry it too, for an item it left because
        /// it's Locked.
        Locked => "locked",
        /// Something else held the item (another app has it open, or the system called it
        /// busy) and still did when the undo last tried. It retries first
        /// (`rollback/in_use.rs`), so this is never a first answer.
        InUse => "in_use",
        /// Undoing a move between two places brought the file home, but the moved copy was in
        /// use, so it's still there too. The row says what came home (`came_home`), and the
        /// next undo removes only the copy.
        MovedCopyInUse => "moved_copy_in_use",
        /// The same, where the moved copy couldn't be removed for another reason (missing
        /// rights, a lost connection).
        MovedCopyStays => "moved_copy_stays",
        /// An earlier undo brought the file home and left the moved copy, or the move stopped
        /// before the original went. Nothing shows that both are untouched, so both stay.
        BothKept => "both_kept",
        /// The file is back in its old place, or never left it, and the moved copy is still there
        /// too: the one in the old place changed since, so both stay.
        HomeChanged => "home_changed",
        /// The same, where the moved copy is the one that changed.
        MovedCopyChanged => "moved_copy_changed",
        /// The file is back in its old place, but the moved copy holds data that couldn't come along:
        /// another program's, beside the file's own (Windows' alternate data streams). It's nowhere
        /// else, so both stay.
        MovedCopyHoldsMore => "moved_copy_holds_more",
        /// The row's stored path names no place undo can act on (relative text, a `..`
        /// name, or anything else the typed app path refuses), so the undo never touches
        /// it. No operation Cmdr journals writes one; it guards a damaged or hand-edited log.
        UnreadablePath => "unreadable_path",
        /// A synchronize run left the item alone because its DESTINATION isn't what the
        /// person reviewed: something appeared where nothing was, or the file there changed
        /// or became a folder (`cmdr_operations`' target binding). Only a sync's
        /// `source_item_done` carries it; no rollback stores it.
        TargetChanged => "target_changed",
        /// A transfer left the item out because the destination can't store its name (too
        /// long, reserved, a character it can't hold), or, for a folder, the name of
        /// everything in it. Only a transfer's `source_item_done` carries it; no rollback
        /// stores it.
        NameRefused => "name_refused",
        /// A transfer left the item out because it has no contents to copy (a symbolic link
        /// onto a share that has none, a device, fifo, or socket), or, for a folder, because
        /// everything in it is one. Only a transfer's `source_item_done` carries it; no
        /// rollback stores it.
        NoContent => "no_content",
        /// A transfer left the item out because it's a broken link: what it leads to is gone,
        /// so there's nothing to copy. Or, for a folder, because everything in it is one, or
        /// because one would have taken its place. Only a transfer's `source_item_done`
        /// carries it; no rollback stores it.
        BrokenLink => "broken_link",
        /// A transfer left the item out because it's a link and the destination's file system
        /// can't hold one (FAT, exFAT). Or, for a folder, because everything in it is one, or
        /// because one would have taken its place. Only a transfer's `source_item_done`
        /// carries it; no rollback stores it.
        LinkNotHeld => "link_not_held",
        /// A copy or move left a symbolic link out because it leads to the very item it would
        /// have replaced, to something in there, or to a folder around it, so replacing that
        /// would have destroyed what the link leads to. Only a transfer's `source_item_done` and
        /// its counts carry it; no rollback stores it.
        LinkToDestination => "link_to_destination",
        /// It would have replaced another item the person picked for the same copy or move, so
        /// both stay. Only a transfer's `source_item_done` and its counts carry it; no rollback
        /// stores it.
        AlsoPicked => "also_picked",
        /// A copy or move left out a link that leads back to a folder it's in, so following it
        /// would go in circles. Only a transfer's `source_item_done` and its counts carry it; no
        /// rollback stores it.
        LinkLoop => "link_loop",
        /// A copy, move, delete, or trash found the picked item gone before it got to start, while
        /// it waited its turn or since the person reviewed it. Only that operation's
        /// `source_item_done` and its counts carry it; no rollback stores it.
        SourceGone => "source_gone",
        /// "Move into the archive" kept the original: it changed since it was packed, or nothing
        /// shows that the archive holds it whole. Only that removal's counts carry it, and its
        /// `appeared_during_move` says which of the two; no rollback stores it.
        OriginalKept => "original_kept",
        /// Undoing an edit found no kept original to put back: its time was up, or the OS cleared its
        /// temp folder. The operation then ends as [`NotRollbackableReason::OriginalNoLongerKept`].
        KeptOriginalGone => "kept_original_gone",
        /// An agent's copy, move, or compress left the item out because the host keeps it from agents:
        /// credentials, Cmdr's own data, what starts programs. Only a transfer's
        /// `source_item_done` and its counts carry it; no rollback stores it.
        Protected => "protected",
        /// An agent's copy or move left a symbolic link out: it never follows one inside a folder,
        /// and this link couldn't land as a link. Only a transfer's `source_item_done` and its
        /// counts carry it; no rollback stores it.
        LinkNotFollowed => "link_not_followed",
    }
}

impl SkipReason {
    /// Why an item a volume refused stays: held by something else, or not doable.
    pub fn of_refusal(refused: &cmdr_fs::volume::VolumeError) -> Self {
        if refused.is_in_use() { Self::InUse } else { Self::Failed }
    }

    /// Whether the file is back in its old place all the same, with its moved copy still there.
    pub fn is_home(self) -> bool {
        matches!(
            self,
            Self::MovedCopyInUse
                | Self::MovedCopyStays
                | Self::BothKept
                | Self::HomeChanged
                | Self::MovedCopyChanged
                | Self::MovedCopyHoldsMore
        )
    }

    /// Whether something else held the item, or its moved copy, so another try may do.
    pub fn is_in_use(self) -> bool {
        matches!(self, Self::InUse | Self::MovedCopyInUse)
    }
}

token_enum! {
    /// Whether an operation's `operation_tree_dirs` rows are exact, the nullable
    /// `operations.tree_summary` column. NULL means unbuilt: an op journaled before the
    /// summary existed, or one whose summary write failed (it's rebuilt from its rows
    /// on demand). Every op opened since is `Built` from its first row.
    pub enum TreeSummaryState {
        Built => "built",
    }
}

/// Which outside agent an operation is credited to. Plain values: the log neither knows how
/// an agent is identified nor decides anything by it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[allow(
    missing_docs,
    reason = "a wire type: every `///` here reaches `bindings.ts` as JSDoc, so its fields and variants stay as they ship"
)]
pub struct OperationAgent {
    /// A hash of what the OS proves about the agent: the same agent, the same id.
    pub id: String,
    /// The name the OS gives it, never the one it gives itself.
    pub name: String,
    /// Whether the OS vouches for who this is. `false` means any program could have run as
    /// this one, so a surface marks the name unverified.
    pub verified: bool,
    /// What the agent calls itself, when it said. Its own claim: never shown as its name.
    pub client_name: Option<String>,
}

/// One operation's id: the managed operation's UUIDv7
/// ([`new_operation_id`](crate::new_operation_id)), reused as its journal row's
/// key. The journal's API takes this, so an id can't be swapped with a volume
/// id or a path where both are strings; a plain `String` only crosses IPC and
/// sits in the store's rows.
///
/// Two doors in, both named: [`new_operation_id`](crate::new_operation_id) mints
/// one, and [`OperationId::from_wire`] adopts text that already IS an op id (an
/// IPC argument, a store row, an event's field). ❌ No blanket `From<String>`:
/// that would let a volume id or a path become an op id by `.into()`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OperationId(String);

impl OperationId {
    /// An op id that arrives as text: an IPC argument, a store row, or an
    /// event's field. Never a fresh id (that's [`new_operation_id`](crate::new_operation_id)).
    pub fn from_wire(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id as text, for the store, a log line, or the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Lets a map keyed by `OperationId` answer a lookup by the `&str` a wire row
/// or an event carries, without minting an id to ask. Sound because the
/// id hashes and compares exactly as its text does.
impl std::borrow::Borrow<str> for OperationId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for OperationId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// An op id a test spells out (`"op-copy"`).
#[cfg(test)]
pub(crate) fn test_op_id(id: &str) -> OperationId {
    OperationId::from_wire(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only Ask Cmdr's own proposal turns mixed when a person changed it.
    #[test]
    fn a_review_edit_turns_only_the_agents_proposal_into_mixed_provenance() {
        assert_eq!(Initiator::Agent.after_review(false), Initiator::Agent);
        assert_eq!(Initiator::Agent.after_review(true), Initiator::AgentEdited);
        assert_eq!(Initiator::AiClient.after_review(true), Initiator::AiClient);
        assert_eq!(Initiator::User.after_review(true), Initiator::User);
        assert_eq!(Initiator::AgentEdited.after_review(true), Initiator::AgentEdited);
    }

    /// Every variant round-trips through its token, and tokens are unique within
    /// an enum. This guards the stable-token serialization contract: a fumbled
    /// token would silently corrupt reads of stored rows.
    #[test]
    fn tokens_round_trip_and_are_unique() {
        macro_rules! check {
            ($($ty:ident),+ $(,)?) => {$({
                let mut seen = std::collections::HashSet::new();
                for &variant in $ty::ALL {
                    let token = variant.as_token();
                    assert!(seen.insert(token), "duplicate token {token:?} in {}", stringify!($ty));
                    assert_eq!($ty::from_token(token), Some(variant), "round-trip {token:?}");
                }
                assert_eq!($ty::from_token("definitely-not-a-token"), None);
            })+};
        }

        check!(
            OpKind,
            ArchiveSubkind,
            Initiator,
            ExecutionStatus,
            RollbackState,
            NotRollbackableReason,
            SearchCoverage,
            SearchCoverageReason,
            EntryType,
            RowRole,
            ItemOutcome,
            TreeSummaryState,
            SkipReason,
            NotTransferredReason,
        );
    }
}
