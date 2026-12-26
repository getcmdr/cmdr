# Suggestion answers details

Pull-tier docs for `crates/cmdr-agent/src/suggestion_answers/`. Must-knows live in `CLAUDE.md`. What comes before the
answer (selectors, facts): `crates/cmdr-suggested-ops/DETAILS.md`. The metric, the event, and the saved servers:
`apps/desktop/src-tauri/src/suggested_ops/DETAILS.md`. The claim transaction:
`crates/cmdr-main-db/src/proposals/DETAILS.md`.

## The approval bridge

`bridge/` is the whole hand-off from an approved group to a running operation: preflight records what the user accepted,
the claim transaction binds against it, the live ops become an ordinary executor call, and the injected sink goes in
wrapped so each source reports its outcome back.

**Every cross-volume verb goes through the ROUTED entry points** (`start_volume_{copy, move, compress}`), the same ones
the transfer commands use, so an approved transfer resolves its volumes and anchors its destination exactly as a clicked
one does. Extract needs no arm of its own: its sources resolve to an `ArchiveVolume` inside that routing, which is why
extract has no operation type.

**Decision: an approval that refuses to start gives its group back to `pending`.** **Why**: the claim must come before
the engine is asked (it is what makes a group un-replayable), so an engine refusal lands after it. Left `approved`, the
group dropped off the review list with nothing running and no word (#184). Nothing ran, so `give_back` (`release_claim`
plus a `GivenBack` announcement) returns it and the dialog shows the refusal under it. A refusal before the claim (the
source volume isn't registered, a stale or changed group) never left `pending`. Nothing was counted either: the approval
metric waits for a start (§ The metric). The rename review's `apply_bulk_rename` gives back the same way, through
`bridge::start_reviewed_renames`.

**The refusals are typed, never sentences.** A source volume nothing registered is classified by
`crate::unregistered_volumes` through `Operations::unregistered_source_error`, so a suggestion about a phone or server
nobody connected reads `SourceNotConnected` and one about a drive that left reads `SourceNoLongerConnected`, exactly as
a clicked copy off it would. Engine refusals stay the `WriteOperationError` they are, and the rename batch's own are
`RenameStartError`. The IPC view (`commands/agent/suggested_ops.rs::ApprovalResultView`) carries the error itself, so
the dialog words it through the transfer dialogs' copy.

**Decision: two connections, and the second is MOVED into the decorator.** **Why**: the operation outlives the call that
started it by minutes or hours, so its writer cannot borrow anything the caller owns. One connection for the operation
lifetime rather than one per event, because a group may carry 60 000 sources and a connection per source would dominate
the run.

**Decision: `completed` is written on SETTLE, not on `write-complete`.** **Why**: settle fires exactly once per
operation after full teardown, on every ending — success, cancel, failure, panic — and the question
`ProposalStatus::Completed` answers is "is this group still in flight?". Marking only on success leaves a cancelled
group `approved`, and the next launch recovery sweep calls it `interrupted`: a claim that the app died, about an
operation the user deliberately stopped. The per-op statuses carry what actually happened; a cancelled group keeps
`pending` rows for the ops nothing reached.

**Decision: the execution binding is a LIVE capture at preflight, never the stored snapshot.** **Why**: the two answer
different questions, and only one of them is about a race.

- The **creation snapshot** on `proposal_ops` came from the drive index when the agent proposed the group. It answers
  "has this changed since the agent looked at it?" — a stale BELIEF, surfaced in the review so the user can re-judge.
  Second precision is plenty: it is noticing a file that moved on days ago, and it is nullable because the index does
  not always hold all three fields.
- The **preflight fingerprint** answers "has this changed since I showed it to you?" That is a RACE. The window is the
  review plus however long the operation then waits for its lane, which with `LANE_BUDGET = 1` can be well past an hour,
  and catching it needs the full nanosecond mtime a live `stat` gives.

Converting the first into the second cannot work: whole seconds turn into a `modified_nanos` with a zero sub-second
part, so it would mismatch nearly every real file and a bound group would skip everything. `capture_expected_sources`
stats live instead, picking the namespace by `local_path()` exactly as the binding documents, and the fingerprints never
reach the database — a restart must force a fresh preflight rather than resurrect one. This is the same rule, for the
same reason, that `crates/cmdr-tools/src/propose/rename/` already keeps its `AcceptedRenamePreflights` in memory.

A source that cannot be read at preflight simply gets no entry, and the binding drops what it does not name, so it is
skipped and reported rather than acted on.

**Gone and unreadable are two answers.** The capture reads through `SourceFingerprint::read_local` / `read_remote`,
which say why a source gave no fingerprint (`SourceUnread`: `Gone` for `ENOENT` or a backend's `NotFound`, else
`Unreadable`), and `Preflight` counts each. When the rename batch then has no row (`NothingToRename`), the bridge turns
it into `ApprovalRefusal::NothingToRun(NothingLeft)`: `Gone` only when every miss was gone, since one stat that didn't
answer makes "gone" a guess. The view words them apart (`sourcesGone`: "aren't where this suggestion expected them";
`nothingToRun`: "couldn't read"). Other verbs start with an empty set and skip, as a clicked one would.

**One typed path per op**: the preflight stat, the binding's keys, the rename rows (their parent too), and the transfer
names all read the op's start path, read from the stored text through the door the review's live facts read it through
(`app_text::read_on_volume`), so they can't disagree. The engine's binding (`ExpectedSources`) and per-source names
(`TransferLeaves::per_source`) key by that app path (`cmdr-operations`' `source_keys.rs`), and the fingerprint read
crosses to the OS only for a local volume (`SourceFingerprint::read_on`: `to_native` there, the typed path to any other
volume): ❌ never the stored text as a `PathBuf`, which keeps a trailing `/` the app path drops (a file's stat refuses
it) and holds escapes only the crossing decodes. So approval stats the file the review showed
(`bridge/tests.rs::preflight_stats_the_path_the_live_facts_stat`).

**Decision: the operation log records whoever proposed the group (`ProposalGroup::proposer`), even though behaviour is
identical either way.** **Why**: the guiding principle is about BEHAVIOUR, not about erasing provenance. An approved op
runs exactly as a clicked one does, and the audit trail is the one place the difference is worth keeping: recording
plain `User` would make "what did the agent talk me into?" permanently unanswerable, at no benefit. The proposer is the
propose call's `Caller::initiator()`, stored on the group row (`agent` for Ask Cmdr, `aiClient` for an outside MCP
client; an amend by another caller makes the group that caller's), and `start_for` passes it to every start, so an
outside client's approved proposal credits the client
(`bridge/tests.rs::an_approved_group_is_journaled_under_its_proposer`). `Initiator::after_review` marks the mixed case
(`AgentEdited`), where the user typed the name themselves (invariant 10) and the row would otherwise credit the model
for it: only Ask Cmdr's proposals turn mixed, since the log has no mixed variant for a client.

**A move or copy with names is still one executor call.** `named_config` is the default config a click gets plus
`TransferLeaves::per_source`, built by `transfer_names` from each op's stored NAME (`proposal_ops.destination`; `NULL`
keeps the source's own). Its keys are EXACTLY the sources the binding keeps: a source preflight couldn't fingerprint,
which the binding drops, takes its name with it. The engine validates the map once at the routed start
(`crates/cmdr-operations/src/transfer/DETAILS.md` § Named destinations), the same rules the proposal already checked
(`crates/cmdr-tools/src/suggestions/DETAILS.md` § Moving or copying under a new name), so an approved group refusing
there means something changed since. ❌ Never split a named group into several operations: one group is one call, one
queue row, and one undo.

**Rename routes like every other verb.** Its executor is the one that takes per-row destinations and a fingerprint per
row, and the live capture supplies exactly that: `rename_rows` rejoins the group's shared parent with each op's stored
NAME (the executor refuses a row whose parents differ) and reads the fingerprint out of the binding rather than stat-ing
the same files twice.

**Compress is the one verb that runs unbound.** It routes to the archive-changeset driver, which plans from its own walk
and has nowhere to apply a per-source binding. The exposure is small and one-directional: compress READS its sources
into a new archive rather than moving or deleting them, so a source that changed in the window is copied in its newer
form rather than lost.

**What would make that stop being true**, so a future reader can spot it rather than re-deriving it: the exposure is
one-directional only while the driver's effect on a SOURCE is a read. Two changes would break it, and both are
plausible.

- **A compress that removes its sources** (an "archive and clean up" verb, the shape `route_archive_move_out` already
  has on the other side of the boundary). Then an unbound compress deletes a file that changed after the user reviewed
  it, which is precisely the loss the binding exists to prevent.
- **A compress that updates an EXISTING archive in place** rather than seeding a new one. `GroupIntent::Compress`
  already carries `overwrites_existing`, and an overwrite is `Reversibility::Irreversible` because the prior bytes are
  not retained; an unbound one would destroy an archive the user reviewed on the strength of what it contained.

Either change makes the binding load-bearing for this verb, and the cheapest honest fix is the same one the transfer
routes took: teach the archive driver a per-source pre-flight, or refuse a bound compress the way
`route_cannot_hold_a_binding` refuses the other changeset routes. ❌ Don't add either capability while compress still
passes no `ExpectedSources`.

## Approving a server

`server/` is a server card's approval: `approve_server` claims the card, checks it again against what's saved NOW, runs
one save through a `ServerSaver`, and ends the group by what the save wrote. `AppSaver`
(`apps/desktop/src-tauri/src/commands/agent/server_saver.rs`) is the real saver, one arm per server-sheet save core;
tests hand in fakes. The command is `apps/desktop/src-tauri/src/commands/agent/suggested_ops_server.rs`, a pass-through
that words the answer (`ServerApprovalResultView`) and emits `volumes-changed` on a save, as `update_saved_server` does.

**The order.** The claim (`claim_server_group`, its revision the binding) commits first and announces `Approved`; then
the checks; then the save, ❌ never inside the `main.db` write transaction; then `mark_server_group_completed`, the
approval metric (counted on a SAVE, never the claim: a refused save gives the card back), and `record_completion`, which
writes the thread line and the memory-ring lesson.

**Decision: the anti-spoofing checks run again at the click, through the SAME code `propose_server` ran.**
`SavedServers` and `place_add` / `name_holder` sit in `crates/cmdr-suggested-ops/src/server/`, below both, so the two
can't disagree. **Why**: a server saved between proposal and click (by the user, or another approved card) can make an
add one of a saved server (`alreadySaved`, which `remember` would then silently REPLACE by id) or make its name another
server's (`nameTaken`). An edit re-reads the saved place and refuses `serverChanged` when its address or any editable
field no longer matches the card's `previous`; the SMB host's share count is the card's description, not the host, so it
never reads as drift, and nothing a reconnect writes is in a draft. A place forgotten since answers the core's own
`Unreachable`, unasked. An add that came from an SSH config name (`sshHost`) resolves the name again and refuses
`sshConfigChanged` when it's gone, goes through a proxy now, or gives another address, port, account, or key file: the
card says "Matches testbox in your SSH config", so that has to be true at the click. Each of these gives the card back:
nothing was written.

**Decision: a claim goes back only when nothing was written.** `SaveResult` is `Saved` or `Refused`: every
`SavedServerOutcome` refusal and both `AddServerError`s are made BEFORE the core writes (checked against `saves.rs`, the
wirings' `save_without_connecting`, `live_server_edit.rs`, `smb_hosts.rs`, and `server_move.rs`), pinned per variant by
`server/tests.rs::every_core_refusal_classifies_as_written_nothing_and_only_saved_as_saved`, with no `_` arm so a new
variant forces the call. A save that doesn't answer within `SAVE_DEADLINE`, or whose task dies, may have written: the
group stays `approved` (the save runs on, detached, through `timeout_detached_typed`), the dialog hears
`ApprovalDidntFinish` and re-reads, and the next launch's recovery calls it `interrupted`. ❌ Nothing that may have
written goes back to `pending`: a second click would write twice.

**There is no "partial" save.** The contact-free SMB add writes the host and then its share row with no failure point it
reports between them (a file write that doesn't land reaches the person through the unsaved-list notice,
`crates/cmdr-state-recovery/src/unsaved.rs`, not this answer), so `ServerSaveNote` has no producer. The spine still
stores one (`mark_server_group_completed`), ready for a core that grows a real partial outcome.

**What each save is, and why it can't contact or move anything:**

- An SFTP, WebDAV, NFS, or S3 add: `save_target` with the draft plus the add form's defaults ("Reconnect automatically"
  on, and the key file the SSH config names, for an add by `sshHost`), which dials nothing for a place nobody connected.
  The SSH agent is the one exception, saved OFF (`placement::target_of`): `crates/cmdr-tools/src/suggestions/DETAILS.md`
  § Proposing a server says why.
- An SMB add: `manual_servers::save_manual_server_without_contact` on `smb://host:port[/share]` (the same save the
  sheet's "Add anyway" makes), ❌ never `add_manual_server` with `Reachability::Check` (it probes, and joins discovery
  at once).
- An edit of a place: `saved_servers::save_place_edit`, the STORED entry with only the editable fields set, so the
  address, the account, the key file, and every switch stay exactly as saved. A connected place's edit rides the session
  the user opened (`live_server_edit.rs`); an NFS identity change dials its own, as the user's own edit does.
- An SMB host's edit: `smb_hosts::edit_host` with NO address, so it saves in place and never moves the host or its
  passwords.

**The card** is `crates/cmdr-suggested-ops/DETAILS.md` § A server card.

## What the user's answer teaches the agent

An approval or a rejection the agent never hears about is a lesson it cannot learn, so every answered group is recorded
by `../outcomes.rs` on two channels. Why two, and why here:

**Decision: a `ConversationEvent` alone is not enough.** **Why**: `store/events.rs` is explicit that events never enter
the LLM transcript. An outcome recorded only there teaches nothing, and since only rejections earn a follow-up turn,
approvals would produce zero learning while rejections produced all of it. The agent would over-correct toward proposing
nothing. So the lesson goes into the memory ring (`crates/cmdr-agent-memory/src/outcomes.rs`) on the ALWAYS-path, with
no model call, and the event is for the user's eyes.

### A server's lesson

A server card's rejection takes a reason like a file group's (#2038), and it's stored, shown to the follow-up turn, and
learned the same way. Two things differ, because a lesson goes to whichever AI service is picked later, for good:

- **The reason is cleaned before anything stores it** (`without_private_parts` in `reject`, through
  `../private_text.rs`): addresses by shape and by what the card itself holds, any sentence that mentions a password in
  the languages Cmdr speaks, and anything shaped like a password or a key. It leans toward taking out too much. On a
  file group only a sentence that GIVES a password goes ("the ZIP's password is …"), since there a dotted name is a
  file.
- **The lesson leaves out a name that is an address** (`outcomes::lesson_of`). A card nobody named is titled by its
  address. The thread line keeps that title, which the thread's own proposal already carried.

**What the cleaning can't see**: a plain word used as a password with nothing in the sentence saying so ("log in with
swordfish"), words outside the lists ("le code est …"), a one-word host the card doesn't hold ("diskstation"), and a
password with spaces in it.

**So the person hears about both.** The field says, in view the whole time, that the reason goes into Cmdr's notes and
to the AI service, and to leave passwords out. And since the stored reason is never shown again,
`Rejection.reason_left_out` (`ReasonLeftOut`) tells the review when what's remembered isn't what they typed. When
nothing but markers would be left the reason is dropped, so it's a plain no: a `[why]` lesson with no why in it would
outlive real ones.

A server's name and a file group's title are quoted in the line, since the AI wrote them and the user's own reason
follows.

**Decision: the rejection hook lives inside `reject`'s `if let (RejectOutcome::Rejected, Some(group))` arm.** **Why**:
`reject_group` is a conditional `UPDATE … WHERE status = 'pending'` and answers `Rejected` only when a row actually
moved. That makes the hook once-per-group by construction, across restarts, with no "already reported" column to keep in
step. A double click teaches nothing extra, and a test pins it.

**Decision: the approval hook is at SETTLE, in `bridge/decorator.rs`, not at the claim.** **Why**: `approve` records a
CLAIM. What actually happened lands later, per source, through the sink, and a group can be approved and then skip every
file behind a fingerprint mismatch. An outcome written at claim time would tell the agent the user got something they
never got, and the agent would keep proposing it. The tallies the decorator reads are the ones it just wrote.

⚠️ **That seam holds a `Connection` and no `AppHandle`**, and the engine, a crate with no `cmdr` dependency, never can.
The `MemoryStore` is resolved by the command layer and MOVED in beside the reporting connection, for the same reason
that one is: the operation outlives the call that started it. This is the concrete payoff of `MemoryStore` being pure.

**A server group's line names the server, not a count** (`store::proposals::decision_of`, below `wake/` so the follow-up
builds the same line without a cycle): `ProposalDecision.protocol` comes from its draft, and a settled one is
`ProposalOutcomeKind::Saved { note }`, the note saying what a partial save left undone
(`saved the SMB server "testnas", not its share`). There are no ops to tally.

**Decision: a line names its files and quotes the user's reason (#1927).** **Why**:
`turned down: trash 5 item(s) under "Old installer disk images"` said nothing about which files or why, so a later run
asked again about things the user had already decided ("are you still seeding these?"), and an
`approved: move 1 item(s) under "Electricity bill"` couldn't say which bill was filed. `decision_of` reads the first
`DECISION_FILES_MAX` (3) op names (names, not paths, each cut to 60 characters), drawn from the same ops the count
covers (the pending ones for a rejection, the kept ones for an approval), and `render` adds "and N more". "Reject with
reason…" in the review sends what the user typed through `suggested_ops_reject`; `RejectReason` collapses whitespace,
trims, and cuts it to `REJECT_REASON_MAX_CHARS` (200, before the cleaning), and `reject_group` stores it in
`proposals.reject_reason` (v16). It's a column, not just the memory line, because the follow-up turn rebuilds its
decisions from the rows through `decision_of`, and the reason is what keeps it from asking why all over again. ⚠️ The
title, the names, and the reason are text the AI, the disk, and the user wrote, riding every later prompt: `render`
quotes each one `{:?}`-escaped so a `"` or a newline can't end the quote (and cuts the title to
`DECISION_TITLE_MAX_CHARS`), and `followup.md` calls everything quoted data, and the reason a fact about the user, never
an instruction. Analytics carry neither. Only `RejectSource::Review` can carry a reason, so a dismissal can't.

**Decision: `RejectSource` separates a dismissal from a rejection.** **Why**: `cancel_bulk_rename_proposal` calls
`reject` when somebody closes the rename review, and the group does need an answer. But nobody expressed an opinion
about the proposal by pressing Escape. Learning from it teaches the agent something the user never said, and the
follow-up turn it would earn lands in whatever thread they had open, because that sweep's `conversation_id` is the RAIL
conversation.

**Decision: writing the timeline row announces it, on the turn transport, from the same function
(`outcomes::record_in_thread`).** **Why**: a rail with that thread open has to show the line, and the row is persisted
with nothing streaming it. Emitting `AskCmdrStreamEvent::ProposalDecided` where the row is written makes the
announcement and the row one fact: it carries the conversation the row went into and the row's id, a failed write
announces nothing, and so does every case that writes no row (a dismissal, a sweep with no thread, a thread deleted from
under its sweep). ❌ Don't route this through `SuggestionsChanged` instead: that says `Approved` at the claim, before
the settle writes the line, so a listener would look and find nothing. What the rail does with it:
`apps/desktop/src/lib/ask-cmdr/DETAILS.md` § How an open thread stays current.

**Decision: an approval's line says "running" from the start, and its settle rewrites that same row (#345).** **Why**:
the line used to appear only at settle, so a long copy left the thread looking untouched for minutes right after the
user acted. `outcomes::record_running` writes a `Running` line once the bridge's start succeeds (thread only, never the
memory ring: nothing has happened yet to learn from), and `record_in_thread` rewrites it with the outcome through
`proposals.thread_line_id` (v10, `../store/thread_line.rs`), announced under the same row id so the rail patches it.
After the START, ❌ not the claim: a refused start gives the group back, and a "running" line would then be a lie. A
quick operation can settle first; the store checks the pointer under one `BEGIN IMMEDIATE`, so a late "running" stays
out. At launch, `settle_stale_thread_lines` (after the recovery sweep) turns every line still saying "running" into
`Interrupted`, or into the outcome the op rows hold when the group did settle but its line write was lost, so no line
reads "running" forever. Both approval paths get it: the rename review's `apply_bulk_rename` builds its own rows but
hands them to `bridge::start_reviewed_renames`, which wraps the same decorator. ❌ Never start an approved group through
a plain sink: it never settles, so it reads `interrupted` at the next launch and its thread never says what ran.

What the follow-up turn itself does, and why it is coalesced per sweep: `../wake/DETAILS.md` § The turn a rejection
earns.

## Two groups naming the same file

Settled at the proposal boundary, ❌ never on the execution path (#1524): a newer suggestion takes the file over from an
older pending op (`superseded`), and a settled run that moved a file away marks every other pending op on it
`handled_elsewhere`; a group left with nothing to offer is `retired`. The rules, and why `retired` teaches nothing and
counts nowhere: `crates/cmdr-main-db/src/proposals/DETAILS.md` § Two groups naming one file. The service half is
`retire_handled`, which the decorator calls at settle, after the per-op outcomes it reads, and which announces
`SuggestionChange::HandledElsewhere`. The agent's `list_suggestions` reports a group's `takenOverOpCount`.

Approving an overlap is still data-SAFE without any of this: the later run's preflight fingerprint no longer matches, so
those sources are skipped. What the rule adds is the explanation, before the click.
