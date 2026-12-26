# Suggested ops details

Pull-tier docs for `suggested_ops/`. Must-knows live in `CLAUDE.md`; the persistence layer is
`crates/cmdr-main-db/src/proposals/DETAILS.md`; what the user's answer does is `../agent/suggestion_answers/DETAILS.md`; the review
surface is `apps/desktop/src/lib/suggested-ops/DETAILS.md`; what wakes the agent to propose at all is
`../agent/wake/DETAILS.md`.

## Why here, and not in `agent/` or `tools/`

**Decision**: proposing sits in a module of its own, below `tools/`; answering sits in `agent/suggestion_answers/`.
**Why**: the propose tools serve outside clients too, which have no assistant, so what they call can't be in `agent/`.
It isn't inside `tools/` either: the review's commands (`../commands/agent/`) and the approval read the same facts,
saved servers, and `suggestions-changed` event, and none of them is a tool. Answering stays above because every answer
ends in the assistant's memory, thread, and wake loop.

## Selectors: proposing 60 000 ops without naming 60 000 paths

The agent can't enumerate 60 000 paths through its context window, so it may propose over a **pattern**: a root, a name
glob, and deterministic predicates (size and modification-time bounds). Every predicate is one the user can check
against the file itself, which is what makes a selector reviewable rather than a claim to take on faith.

Resolution turns that pattern into concrete ops **once, at creation**, and the group's rows are the only account of what
it proposes from then on. Two things depend on that freeze:

- The review dialog shows the pattern and expands to the exact list, so "what the user saw is what runs" is literally
  true.
- Re-resolving at approval would silently widen a group between the review and the click. A file that landed in
  `~/Downloads` while the user was reading would get trashed without ever having been shown.

`../agent/suggestion_answers/tests.rs` pins it with a fake index that counts how often it's asked: after the group exists, the fake grows two more
matching files, and the approval still runs the original two ops with the resolver asked exactly once.

## Why the drive index and not the search module

`search::execute::run_blocking` looks like the natural resolver and isn't: the engine caps results at
`search::types::MAX_RESULT_ROWS` (via `SearchQuery::effective_limit()`) because it serves a ranked, interactive top-k,
and it loads a whole-volume arena to do it. A selector needs the EXHAUSTIVE set. So `DriveIndex` reads the volume's
index DB directly through `Index::read_pool`, resolves the root with `store::resolve_path`, and descends one
directory's children at a time,
carrying each directory's path down rather than reconstructing a path per file.

What it does reuse is the search module's matcher: `CompiledQuery` + `Candidate` decide whether a row satisfies the
selector, so a selector and the search box compile `*.dmg` the same way and fold case the same way. The compile runs
with `Evaluator::Arena { entries: 0 }`, which never refuses a broad query — the scope is one subtree the agent named,
and "everything in this folder" is a legitimate proposal, unlike an unbounded search.

Paths: a non-root volume's index stores them relative to its mount root, so the root is mapped in with
`Index::read_path` and every hit is mapped back out with the mount root from `search::volumes::registry_mount_root`
(the one place that answers "where is this volume mounted", so nothing forks it). On Windows the boot volume is
mount-rooted too (`C:/`, `search::volumes::boot_mount_root`): without it a selector proposed `/Users/…`, a path on no
drive. Resolution sorts by path, so the same
selector over the same index freezes the same op sequence twice running.

A volume that went away while its selector resolved has no mount root left, so `mount_root_to_join` refuses with
`NotOnVolume`: a match named `/Downloads/a.dmg`, with no drive, would be the boot disk's file.

A volume with no live index can still be answered by a sleeping share member's index on disk:
`SelectorIndex::resolve_stored` reads it through `Index::list_children` (read-only, app paths in, listed folders only),
and `resolve_over_share` re-addresses each match onto the root's volume. Only `NotIndexed` falls back. The contract:
`../tools/suggestions/DETAILS.md` § Where a proposal may point.

**Not available through the index today: "last opened".** The plan's flagship example ("installers you've already
opened") wants it, and the drive index carries size, modification time, and inode but no access time. The visit counts
in `visits-{id}.db` are per-FOLDER, not per-file. So a selector can express "old `.dmg` files in Downloads" but not yet
"ones you opened"; wiring an access-time source is its own effort, not a line in this module.

## The display text, and why it carries no prose

`OpSelector::pattern_text` returns `<root>/<glob>` and nothing else. The predicates (age, size) render from the stored
JSON in the review dialog, where they can be localized. A sentence built here ("older than 30 days") would ship one
language into the database, and a proposal that waits two weeks would still be in that language after the user switched
theirs.

## The metric

Acceptance rate is the agent's north-star metric (agent decision D46): a suggestion feature whose suggestions get rejected
is worse than none. `analytics.rs` emits `suggestion_group_proposed`, `suggestion_group_approved`, and
`suggestion_group_rejected`, each carrying the verb token and a coarse count bucket through the shared
`analytics::item_count_bucket` (shared so two dashboards can't end up with two ideas of what "a lot" means).

`suggestion_group_approved` fires from `suggestion_answers::started`, which both approval paths (the bridge's `approve_and_execute` and the
rename review's `apply_bulk_rename`) call only once the operation is running. `approve` is the claim, and a
claim the engine then refuses goes back to pending (`give_back`), so counting there would report approvals nothing came
of and count a re-approved group once per attempt. A started group never returns to pending, so the event fires exactly
once per group that ran. `../agent/suggestion_answers/bridge/tests.rs::an_approval_is_counted_once_when_it_starts_and_not_when_the_engine_refuses_it`
holds it.

**A zero here is only readable against a denominator.** `ask_cmdr_turn`
(`../agent/chat/runtime/analytics.rs`) counts turns and how many of them staged a proposal, which is
what separates "the feature is unused" from "the feature is used and the model never
proposes" from "these events stopped firing". Read the two together; neither answers the
question alone.

An approval is only reported when a claim actually went through — a refused claim is not an approval. A rejection reads
the group's verb and live op count BEFORE the transition, because that's the group the user was looking at when they
said no.

## Saying that the pending set moved

`changed.rs`. The status-corner indicator is always mounted and renders a live pending count, and the review dialog needs to know when the agent amends a group somebody has open. Both are subscribe-shaped, and without an event both would poll `main.db` on a timer — against subscribe-don't-poll and principle 5, for a store that changes a handful of times a day.

`SuggestionsChanged` carries the two counts (so the indicator draws without a follow-up query), the group id when the change was about one group, and a typed `SuggestionChange` reason.

**Decision: the reason travels, rather than being inferred.**
**Why**: the count alone cannot separate "the agent amended the group you have open" from "you just approved that group". Same id, and the dialog's recovery differs completely — one wants the non-destructive "this changed" affordance, the other means the review is over. Without the reason a listener would have to re-query the group's status and guess from the transition.

**Decision: counts come from `COUNT(*)` in one statement (`count_pending`), never from loaded rows.**
**Why**: a group of 60 000 ops is legitimate, and an always-mounted badge must not cost 60 000 rows to draw. Only PENDING groups and their LIVE ops count, so an answered group drops off the badge and a deselected op stops inflating it.

**Decision: an amend announces but does not emit analytics.**
**Why**: two different questions. The acceptance-rate metric counts DECISIONS, and counting a re-propose as a second proposal would inflate its denominator and make an agent that revises its own suggestions look worse than one that doesn't. The event refreshes a VIEW, and a view that missed an amend would show the user stale rows.

❌ No path, filename, rationale, or selector pattern rides on the event. It crosses to every window, and `main.db` is a map of the user's life that stays local.

The emitter is wired once at startup (`init_suggestions_event_emitter`, beside the operation manager's), together with who else hears every move: the activity view (`agent::activity::on_suggestions_moved`), which this module can't name. Before wiring — every unit test — emitting is a silent no-op, and a count that can't be read is logged and dropped rather than propagated: failing an approval that already succeeded because a badge couldn't refresh would be the tail wagging the dog.

## What the review reads beside the agent's words

The dialog's facts are Cmdr's, read through the group's own volumes (`commands/agent/suggested_ops.rs` for the wire, `facts.rs` for the stats and the rules).

**The destination check** (`destination_state`) asks the destination volume for the entry, not `exists`: `exists` folds "the volume refused" into "not there", which would read as "will be created" on a share that only didn't answer. The list runs every group's check at once, each through `timeout_detached_typed` with `io_budget` (2 s, or at least 10 s on a live session). An unregistered volume is classified by `crate::unregistered_volumes`: a saved share or server nobody connected answers `NotConnected`, an id nothing knows answers `Unknown` with a warning. Every `Unknown` logs its reason under `agent::suggested_ops`.

**Both destination checks go through one gate** (`commands/agent/suggested_ops_checks.rs`, #1366). They time out detached, so on a hung kernel mount every list read would leave a blocking thread per group stuck behind it, and a dialog re-opened a few times could fill the 512-thread pool. A check of a destination (one kind: `stat`, or the link walk) still running answers `Unknown` at once instead of starting another, and a shared `BlockingBudget` of eight over both kinds answers `Unknown` at once past it. The admitted check's slot moves into the detached work (the `get_metadata` future, the walk's `spawn_blocking` closure via `write_lands_off_volume`'s `held`), so it frees when the thread does, ❌ never when the read stops waiting.

Gotcha: a `saved` SMB row in the switcher is published ONLY while that share's volume isn't registered (`server_volumes.rs::fold_saved_smb_shares`), so "the share shows `saved`" always means the registry lookup comes back empty. Before #747 that branch answered `Unknown` silently, and every move onto a saved NAS share read "Cmdr couldn't check the target folder" (QA 2026-10, a Downloads cleanup onto `testshare`).

**A trash on a volume with no Trash runs as a permanent delete, and only when the user approved it as one** (David’s call, 2026-10-28). Trash goes through the OS on raw paths (`cmdr-operations`’s `delete/trash.rs::move_to_trash_sync`, `trashItemAtURL`), whatever backend serves the pane. On a volume without a Trash (a network mount) the OS refuses each item with `NSFeatureUnsupportedError`, the engine records `TrashRefusalKind::NoTrashForVolume` per item, the operation completes with every item refused, and nothing is deleted (verified by reading that code path, 2026-10-26). A user-approved action shouldn’t end in a no-op, so the review offers what the delete dialog offers a user there: a permanent delete. `reversible` stays the verb’s own answer (`GroupIntent::reversibility`, the one per-verb source) and a separate read-time fact says what the group runs as instead: `facts.rs::runs_as` answers `RunsAs::PermanentDelete` for a trash group whose source volume says `!Volume::has_trash()`. It’s read at read time because a volume’s state changes while a suggestion waits two weeks. The dialog (`runsAs`) and the agent’s `list_suggestions` both go through `source_runs_as`, so they can’t disagree. The approval sends back the `runsAs` the review showed, and the bridge deletes only when that AND the volume still say so (`bridge::approved_runs_as`): a stale review that offered a trash never becomes a delete nobody saw (it trashes, and the OS refuses each item, as a clicked trash there would), and a drive that gained a Trash since takes the trash. An unregistered source runs as its verb: approving it refuses with its own typed `SourceNotConnected`.

**Read facts cost no I/O.** Names and trash support come from the volume registry (`Volume::name`, `Volume::has_trash`), with `network::server_places::saved_place_name` for a saved place nobody connected, ❌ never a volume discovery per list call.

**Header facts.** `sourceVolumeName` and `destinationVolumeName` are each the registered volume's own name, or a saved place's while nobody connected it (`destinationVolumeName` names the source volume for a rename). Both derive from the STORED ids, so a group the proposal re-addressed onto a live sibling names the volume it will write to, never the one the agent asked for (`tools/suggestions/DETAILS.md` § Where a proposal may point). `sourceFolder` is the `proposals.source_folder` column (v12), written with the op list at creation and on every amend from the paths already in memory (`store::proposals::shared_parent`), so a list refresh reads one column instead of streaming every op path of every group.

**Live facts.** `suggested_ops_live_facts(groupId, offset, limit)` stats one window of a group's ops through the source volume, so the dialog draws a page from the frozen rows first and fills in what's true now. Each op answers `present` (size, modified), `missing`, or `unknown`; per-file trouble is that file's `unknown`, never a command error. The call refuses only when it can't ask at all: no store, no group, or a source volume that isn't connected (`sourceNotConnected`) or left (`sourceGone`). The dialog re-asks on scroll faster than a slow share answers, so stats share `facts.rs`'s per-volume `SOURCE_STATS` budget with the proposal-time snapshot and a rename plan's existence check, and a stat that outlives its deadline keeps its permit until it really ends: a dead mount's stragglers stay counted instead of piling up pool threads, and hold only that volume's permits, so they never starve a stat on another volume (`../tools/propose/DETAILS.md` § Where a plan may point). A stat that only got its permit after its caller stopped waiting doesn't start.

## A server card

**The card** (`server/card.rs::server_card`, `SuggestedGroupView.server`): the fields the click saves in a fixed order,
an edit's old value beside each changed one, `addressIsNew` (no saved server of any protocol is at that host), and an
SMB edit's `sharesAffected`, counted LIVE from the host's group. An add from the SSH config carries its `sshHost`, and an SFTP
add with no key file says the first connect will ask (`asksHowToSignIn`: no key, and the agent is off). All read at list time from cached state, ❌ never the
network.
