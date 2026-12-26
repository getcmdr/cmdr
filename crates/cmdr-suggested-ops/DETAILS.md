# cmdr-suggested-ops: details

Must-knows live in `CLAUDE.md`; the persistence layer is `crates/cmdr-main-db/src/proposals/DETAILS.md`; the app's half
(the metric, the event, reading the saved servers, what the review reads) is
`apps/desktop/src-tauri/src/suggested_ops/DETAILS.md`; what the user's answer does is
`apps/desktop/src-tauri/src/agent/suggestion_answers/DETAILS.md`; the review surface is
`apps/desktop/src/lib/suggested-ops/DETAILS.md`; what wakes the agent to propose at all is
`apps/desktop/src-tauri/src/agent/wake/DETAILS.md`.

## The boundary

**Decision**: proposing sits in a crate of its own, below the app's `tools/`; answering sits in
`agent/suggestion_answers/`. **Why**: the propose tools serve outside clients too, which have no assistant, so what they
call can't be in `agent/`. It isn't inside `tools/` either: the review's commands and the approval read the same facts,
and neither is a tool. Answering stays above because every answer ends in the assistant's memory, thread, and wake loop.
Separate from `cmdr-main-db`, since it needs the drive index and the search matcher, which the database must not drag
in.

What it needs of the app is handed in:

- **The index and the mount roots**: `DriveIndex` holds the app's `Index` and a function from a volume id to its root.
- **What a proposal sets off**: `connect`, once at launch, with a function that counts a proposed group and one that
  hears each move of the pending set. Before it, each logs an error with what is lost and does nothing else, so a launch
  that forgot it shows in the log; `the_app_connects_before_anything_can_propose` holds the order in the app.
- **What's saved**: `server/` takes a `SavedServers`, plain facts the app reads from its stores.
- **A volume**: `runs_as` and `stat_sources` take the `Volume`; the app's `source_runs_as` looks it up.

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

`apps/desktop/src-tauri/src/agent/suggestion_answers/tests.rs` pins it with a fake index that counts how often it's
asked: after the group exists, the fake grows two more matching files, and the approval still runs the original two ops
with the resolver asked exactly once.

## Why the drive index and not the search module

`search::execute::run_blocking` looks like the natural resolver and isn't: the engine caps results at
`search::types::MAX_RESULT_ROWS` (via `SearchQuery::effective_limit()`) because it serves a ranked, interactive top-k,
and it loads a whole-volume arena to do it. A selector needs the EXHAUSTIVE set. So `DriveIndex` reads the volume's
index DB directly through `Index::read_pool`, resolves the root with `store::resolve_path`, and descends one directory's
children at a time, carrying each directory's path down rather than reconstructing a path per file.

What it does reuse is the search module's matcher: `CompiledQuery` + `Candidate` decide whether a row satisfies the
selector, so a selector and the search box compile `*.dmg` the same way and fold case the same way. The compile runs
with `Evaluator::Arena { entries: 0 }`, which never refuses a broad query — the scope is one subtree the agent named,
and "everything in this folder" is a legitimate proposal, unlike an unbounded search.

Paths: a non-root volume's index stores them relative to its mount root, so the root is mapped in with
`Index::read_path` and every hit is mapped back out with the mount root the host answers, from
`search::volumes::mount_root_of` (the one place that answers "where is this volume mounted", so nothing forks it). On
Windows the boot volume is mount-rooted too (`C:/`): without it a selector proposed `/Users/…`, a path on no drive.
Resolution sorts by path, so the same selector over the same index freezes the same op sequence twice running.

A volume that went away while its selector resolved has no mount root left, so `mount_root_to_join` refuses with
`NotOnVolume`: a match named `/Downloads/a.dmg`, with no drive, would be the boot disk's file.

A volume with no live index can still be answered by a sleeping share member's index on disk:
`SelectorIndex::resolve_stored` reads it through `Index::list_children` (read-only, app paths in, listed folders only),
and `resolve_over_share` re-addresses each match onto the root's volume. Only `NotIndexed` falls back. The contract:
`apps/desktop/src-tauri/src/tools/suggestions/DETAILS.md` § Where a proposal may point.

**Not available through the index today: "last opened".** The plan's flagship example ("installers you've already
opened") wants it, and the drive index carries size, modification time, and inode but no access time. The visit counts
in `visits-{id}.db` are per-FOLDER, not per-file. So a selector can express "old `.dmg` files in Downloads" but not yet
"ones you opened"; wiring an access-time source is its own effort, not a line in this module.

## The display text, and why it carries no prose

`OpSelector::pattern_text` returns `<root>/<glob>` and nothing else. The predicates (age, size) render from the stored
JSON in the review dialog, where they can be localized. A sentence built here ("older than 30 days") would ship one
language into the database, and a proposal that waits two weeks would still be in that language after the user switched
theirs.

## Saying that the pending set moved

`changed.rs`. The status-corner indicator is always mounted and renders a live pending count, and the review dialog
needs to know when the agent amends a group somebody has open. Both are subscribe-shaped, and without an event both
would poll `main.db` on a timer — against subscribe-don't-poll and principle 5, for a store that changes a handful of
times a day.

A `PendingMove` carries the two counts (so the indicator draws without a follow-up query), the group id when the change
was about one group, and a typed `SuggestionChange` reason.

**Decision: the reason travels, rather than being inferred.** **Why**: the count alone cannot separate "the agent
amended the group you have open" from "you just approved that group". Same id, and the dialog's recovery differs
completely — one wants the non-destructive "this changed" affordance, the other means the review is over. Without the
reason a listener would have to re-query the group's status and guess from the transition.

**Decision: counts come from `COUNT(*)` in one statement (`count_pending`), never from loaded rows.** **Why**: a group
of 60 000 ops is legitimate, and an always-mounted badge must not cost 60 000 rows to draw. Only PENDING groups and
their LIVE ops count, so an answered group drops off the badge and a deselected op stops inflating it.

**Decision: an amend announces but does not emit analytics.** **Why**: two different questions. The acceptance-rate
metric counts DECISIONS, and counting a re-propose as a second proposal would inflate its denominator and make an agent
that revises its own suggestions look worse than one that doesn't. The event refreshes a VIEW, and a view that missed an
amend would show the user stale rows.

❌ No path, filename, rationale, or selector pattern rides on the event. It crosses to every window, and `main.db` is a
map of the user's life that stays local.

The app turns each `PendingMove` into the typed `suggestions-changed` event
(`apps/desktop/src-tauri/src/suggested_ops/changed.rs`) and tells the activity view first
(`agent::activity::on_suggestions_moved`). A count that can't be read is logged and dropped rather than propagated:
failing an approval that already succeeded because a badge couldn't refresh would be the tail wagging the dog.

## A server card

**The card** (`card.rs::server_card`, `SuggestedGroupView.server`): the fields the click saves in a fixed order, an
edit's old value beside each changed one, `addressIsNew` (no saved server of any protocol is at that host), and an SMB
edit's `sharesAffected`, counted LIVE from the host's group. An add from the SSH config carries its `sshHost`, and an
SFTP add with no key file says the first connect will ask (`asksHowToSignIn`: no key, and the agent is off). All read at
list time from cached state, ❌ never the network.
