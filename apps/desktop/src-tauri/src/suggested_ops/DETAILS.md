# Suggested ops, the app's half: details

Must-knows live in `CLAUDE.md`. Proposing itself, selectors, and the pending set's moves are
`crates/cmdr-suggested-ops/DETAILS.md`'s.

## Why the saved servers stay here

`server/` checks a draft against the saved servers and says what an add would save. Its answer is a `ServerTarget`, the
entry the server stores, the Servers commands, and the dials all speak, and its input is those stores' own rows. Those
types are the app's (`network/`, `saved_servers/`), so `server/` can leave once they do.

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

## What the review reads beside the agent's words

The dialog's facts are Cmdr's, read through the group's own volumes (`commands/agent/suggested_ops.rs` for the wire, `crates/cmdr-suggested-ops/src/facts.rs` for the stats and the rules).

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
