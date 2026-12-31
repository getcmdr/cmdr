# cmdr-main-db: details

Must-knows live in `CLAUDE.md`. `main.db` is the app's second durable DB, built on the operation log's proven template
(`crates/cmdr-operation-log/src/store/`); this file records only what's specific to it, and points at the template for
the shared discipline.

## Who sits on it

Three parts of Cmdr share this file and none of them may use another through it: `cmdr-tools` stages proposals, the
app's `ai/` reads and writes the cloud AI consent, and `cmdr-agent` does everything else. So this crate holds what more
than one of them needs and names none of them: the file's lifecycle, the connections, the proposal spine, the consent
records, and the words in `types.rs`. SQL that only the assistant runs (conversations, messages, search, spend, the wake
inbox, the activity rows) is `crates/cmdr-agent/src/store/`'s, over connections opened here.

**Decision**: every migration stays here, those of the assistant's tables included. **Why**: one file has one version
number, so its ladder can't be split between two modules. What a table is for is documented with the code that queries
it: `crates/cmdr-agent/src/store/DETAILS.md` for v2, v8, v9, v14, v15, and v17.

The types keep their names (`AgentDb`, `AgentStoreError`), and so do the log targets (`agent::store`).

## The boundary

- **A crate of its own**, since an edit of the claim transaction or the ladder verifies with
  `cargo nextest run -p cmdr-main-db`, in under a second and without the app, and since `cmdr-tools` and `cmdr-agent`
  both sit on it and can name nothing of the app. `cmdr-agent-memory` reads two things here (`ProposalDecision`,
  `REASON_CLAUSE`) and changes for other reasons, so it's separate.
- **Two questions go to the host**, each as a plain function at the call that needs it. `AgentStore::open` hands over an
  unparseable file: the app sets it aside and tells the person (`state_recovery`), and `None` means it couldn't, so the
  file is deleted. `WritableDestination::new` asks whether a route serves a path: the app's answer reads its `.git`
  toggle, and a copy of the rule here would drift from the routing.
- **Ask Cmdr's switch sits beside the consent** (`switch.rs`): the send gate and the wake's readiness ask the two in one
  order, and tell the person's own off from the organization's. The setting itself stays the app's
  (`settings/ai_gates.rs`).
- **The surface** is the lifecycle, consent, and that switch at the root, plus two public modules, `proposals` and
  `types`. The ladder (`MIGRATIONS`, `run_migrations`), `live_binding`, and the legacy consent seed are public only in a
  `testing` build.

## Why a second durable DB, mirroring the operation log

`main.db` holds agent state (conversations, messages, cost) and lives for years, so it can't be a delete-and-recreate
cache like the drive index or `importance.db`. The operation-log effort built the forward-migration ladder as a reusable
template (agent decision D3: a second consumer proves it generalizes). `migrations.rs` and `connection.rs` mirror the
operation log's structure closely: a `meta` anchor table outside the ladder, one transaction per step, refuse-downgrade,
set aside and recreate only on the typed corrupt-DB sqlite code, and WAL + incremental auto-vacuum pragmas with NO
custom collation (so the file stays `sqlite3`-inspectable). The two ladders are deliberately separate copies of the same
tiny mechanism (each store self-contained, no cross-subsystem coupling); the `token_enum!` macro is duplicated in
`types.rs` for the same reason.

## v1 DDL rationale (`migrate_v1_initial`)

The exact schema is in `migrations.rs`. The non-obvious choices:

- **`conversations.origin` is a nullable token column.** NULL means user-started (the only v1 case). It exists as cheap
  insurance so a future notification-spawned thread (the full agent's proactive surfaces) is a column value, not a
  migration (spec §3). The typed `ConversationOrigin` (`types.rs`) carries the one anticipated `Notification` token; v1
  never writes a non-null origin.
- **`messages.content_blocks` is typed JSON**, the serialized `Vec<AgentPart>` from the `AgentLlm` seam. The opaque
  provider reasoning blob rides inside it and is backend-only — it must never reach the frontend. `text_for_search` is
  the plain user+assistant prose extracted at insert (never tool blobs), the only thing the FTS index sees. A user row
  opens with an `Envelope` part (the context it was sent with, rendered; `crates/cmdr-agent/src/chat/DETAILS.md` §
  Anatomy of one call), never indexed or shown. No migration: the column is schemaless JSON. **The downgrade cost**
  (accepted, as for the event kinds below): `AgentPart` has no tolerant parse, so a build from before the `Envelope`
  part can't load, or send into, a thread holding one. The same goes for an `AboutCard` part. Inside that part, what a
  build can't read is dropped alone (`crates/cmdr-agent/src/chat/DETAILS.md` § The handed-over card), and its path and
  AI take are indexed.
- **`prompt_tokens` / `completion_tokens` are nullable** (assistant turns only).
- **`messages_fts` is external-content FTS5** (`content='messages'`, `content_rowid='id'`): the index stores the term
  data but not a copy of the text, pointing back at `messages.id`. Three triggers keep it in sync — insert indexes,
  delete de-indexes (the `'delete'` command), update does both. There is no in-tree trigger-based FTS pattern to copy
  (the operation log folds a column in Rust instead), so these were authored fresh and are the area most prone to a
  subtle desync.

## FTS5 comes from `bundled`, not a feature

rusqlite 0.39 has no `fts5` feature; the FTS5 module is compiled into the `bundled` SQLite amalgamation by default. So
enabling FTS5 was a no-op on `Cargo.toml` (the plan assumed a feature flip). The guard against a future bundled build
dropping FTS5 is `fresh_open_builds_current_schema`, which runs a `MATCH` against the empty index.

## v4: the proposal spine

`proposal_sets` / `proposals` / `proposal_ops` / `proposal_acceptances`, the durable half of the suggested-ops feature.
The tables, the lifecycle machine, the claim transaction, and their DDL rationale live with the code:
`proposals/DETAILS.md`. The one thing worth knowing from up here is that `proposal_sets.conversation_id` breaks this
DB's usual pattern — nullable and `ON DELETE SET NULL`, where `messages` and `cost_meter` cascade — because a decision
record has to outlive the chat thread that produced it.

## v10: `proposals.thread_line_id`

The `messages` row a decided group's thread line lives in, so an approval's "running" line can be rewritten in place
when it settles. `ON DELETE SET NULL`. Its rationale and the writes that use it: `proposals/DETAILS.md` § A decided
group's thread line.

## v11: `proposals.revision`

Bumped by every amend, so an approval binds the version of a group the user read. Rationale and the check:
`proposals/DETAILS.md` § What preflight accepts.

## v12: `proposals.source_folder`

The folder every op of a group sits directly in, NULL when they span folders, written with the op list. The step
backfills existing groups once by streaming their paths, with the rule COPIED into the step so it keeps doing what it
shipped doing. Why a column: `apps/desktop/src-tauri/src/suggested_ops/DETAILS.md` § What the review reads beside the
agent's words.

## v13: `proposal_server_drafts`

The server a zero-op `add_server` / `edit_server` group proposes, one row per group, cascading with it and written in
the group's own transaction. Rationale, the claim it feeds, and why the spine writes it when rename's producer writes
its own sidecar: `proposals/DETAILS.md` § A server group.

## v16: `proposals.reject_reason`

What the user typed when they turned a group down with "Reject with reason…", NULL for every other answer. Written by
`reject_group`, read back by `decision_of` for the memory line and the follow-up turn alike. Why a column:
`crates/cmdr-agent/src/suggestion_answers/DETAILS.md` § What the user's answer teaches the agent.

## v18: `proposals.proposer`

The operation-log initiator token (`agent`, `ai_client`) of whoever proposed the group: the propose call's
`Caller::initiator()`, written by `create_group` and rewritten by `repropose_group` (an amend by another caller hands
the group over). The approval bridge credits it (§ "The operation log records whoever proposed the group" in
`crates/cmdr-agent/src/suggestion_answers/DETAILS.md`). `NOT NULL DEFAULT 'agent'`, so a group stored before v18 reads
as `agent`: what every stored group was credited as. `read.rs` reads it as the last of `GROUP_COLUMNS`; a summary's
count columns follow it.

## v19: the tools' new names

Ask Cmdr's stored calls (`messages.content_blocks`) take the names their tools got in #1995: a call's `tool`, and the
`name` in a `use_tool`'s arguments. Five old names belong to another tool now, so an old `copy`, which opened a dialog,
would otherwise show and replay as today's `copy`, which copies.

- Only calls change. What a tool answered, what `tool_details` was asked, texts, and a provider's reasoning state stay
  as they were, so an old answer can still name a tool the old way. A model that follows it is refused with the new name
  (`crates/cmdr-tools/DETAILS.md` § Old names).
- A provider's signature on a call stays beside the new name. Gemini checks one only on the current turn's calls
  (`apps/desktop/src-tauri/src/agent_llm/DETAILS.md`), and a chat goes on with a new turn after an update; no live
  thread has shown it yet.
- A row that isn't JSON is skipped, since one bad row mustn't keep the database from opening.
- `agent_activity.tool` needs nothing: only reads of contents and memory writes land there, and none of the 15 is one.

## The `meta` table's app-state rows

Beside `schema_version`, `meta` holds app state that isn't a preference: the consent records (`consent.rs`) and the wake
loop's refusal streak (`wake_refused_streak`, `crates/cmdr-agent/src/store/inbox.rs`; zero deletes the row), so the
status corner's `providerRefusing` notice survives a restart. Why the streak persists and how a launch keeps it:
`crates/cmdr-agent/src/wake/DETAILS.md` § Three.

## Wiring

`cmdr_agent::start(app)` (in `crates/cmdr-agent/src/lib.rs`, modeled on `operation_log_host::start`) opens the DB
through `cmdr_agent::store::open_main_db`, over `AgentStore::open` (which runs the schema lifecycle) and registers an
`AgentDb` handle in managed state. `AgentDb` holds the DB path and hands out read/write connections; the chat runtime
owns the write-connection lifetime and single-writer discipline (the store itself does not add a writer thread).
