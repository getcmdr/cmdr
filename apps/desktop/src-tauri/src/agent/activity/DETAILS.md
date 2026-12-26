# Activity view backend: details

Must-knows in `CLAUDE.md`. Issue #198, decided 2026-12-19: one surface over the existing stores plus a small table for
the gaps; a `source` that can name an outside client; a read row says the path, the tool, and whether the provider saw
text from it, never the content; its own window, like the transfer queue.

## What each store contributes

- **`agent_activity`** (`main.db`, v17; DDL rationale in `crates/cmdr-main-db/src/migrations.rs`):
  - `file_read`: every successful `Access::ReadContents` call Ask Cmdr made (`inspect_file`, `image_facts`,
    `search_photos`, `about_item`, `find_copies`), on any turn. Picked by access class, so a new content tool is covered
    without an edit. `TextReach`: `find_copies` is `no_text` (it answers places and counts); every other content tool
    hands text to the model, `local_model` on a local server, `cloud_provider` otherwise.
  - `memory_write`: every successful `Access::Memory` call (`memory_write`, `memory_edit`). The mechanical
    `outcomes.md` ring isn't the agent's decision, so it isn't recorded.
  - `quiet_wake`: a wake that called `nothing_to_suggest`, its digest folders, and its reason.
- **The proposal spine** (`main.db`): one entry per group at its `created_at`, carrying its current status. Who: the
  sweep's thread origin (`notification` is a wake, anything else the chat); no thread (deleted, or an outside client's
  proposal) is `Unattributed`: the view reads the thread's origin, ❌ not the group's `proposer` (which an approval credits).
- **The operation log** (`operation-log.db`): ops whose initiator is `agent` / `agent_edited` (Ask Cmdr) or
  `ai_client` (an outside client), through `cmdr_operation_log::query::operations_started_by` (keyset).
- **The security log** (`security-events.jsonl` plus its `.1`): consent given and withdrawn, the MCP server switch,
  refused MCP requests, outside clients' content reads, and content refusals (`../../host_wiring/agent/security.rs` is the list;
  everything else is skipped). Re-read per page: the file is at most about 2 MiB. Ids are line positions from the
  oldest kept line, so a rotation may repeat or skip one line across a page boundary.

## Decision: reads on every turn, not only wakes

The card named the wake's reads as the privacy gap (nobody watching). Chat reads are recorded too, so the "Reads" filter
answers "what did the provider see" completely; the rail's per-tool lines live in a thread the user can delete, and this
record outlives it (`conversation_id` is `ON DELETE SET NULL`).

## Paging

Each store queries `(at, id) < bound` newest first, up to `limit`; the merge sorts by `(at_ms, store, id)` descending
and cuts to `limit`. `next` is the last entry's key when the page is full. A store ranked before the cursor's store
still owes entries at the cursor's millisecond (`at <= A`), the cursor's own store continues by id, and later stores
have shown theirs (`at < A`). Second-stamped stores (proposals, operations) convert the bound in `Bound::in_secs`.

## Push

`activity-changed` (`{ store }`, no path or content) fires on an `agent_activity` insert, on any `suggestions-changed`
(proposals), on `operations-changed`, and on a recorded security event the view shows (`FromApp`'s security subscriber).
The window refetches its first page on it.

## Retention

`agent_activity` only: rows older than 90 days, then all but the newest 20,000, at launch and every six hours
(`mod.rs`). The other stores keep their own retention, so an entry can outlive or predate its neighbors.
