# Agent store (`agent/store/`)

What only the assistant keeps in `main.db`: conversations, messages (typed `content_blocks` JSON), an FTS5 index over
message text, a per-day cost meter, the wake inbox, and the activity rows. The file, its migrations (these tables'
too), the connections, consent, and the proposal spine: `crates/cmdr-main-db/CLAUDE.md`. Depth: `DETAILS.md`.

## Module map

- `query.rs` — conversations, messages, the cost meter; `search.rs` — thread search + the FTS sanitizer;
  `wake_place.rs` — a wake row's title; `inbox.rs` — the wake inbox.
- `events.rs` — `ConversationEvent`, the timeline half of `messages`; `rows.rs` — the shared insert; `turns.rs` —
  turn-scoped reads.
- `thread_line.rs` — a decided group's one line in its thread (v10), rewritten in place.
- `activity.rs` — `agent_activity` (v17); the merge is `../activity/`.

## Must-knows

- **NEVER feed raw user input into `... MATCH ?`.** Filename fragments (`report(v2)`, `foo:bar`, a bareword
  `AND`/`OR`/`NOT`, an unbalanced `"`) throw an fts5 syntax error, and parameter binding does NOT help: the string is
  parsed as query syntax. Route through `sanitize_fts_query`.
- **`search_conversations` JOINs the FTS match back to `messages`, which MASKS orphan index rows**, so a broken delete
  trigger looks fine through search. External-content FTS5 desyncs easily, so test de-indexing against `messages_fts`
  directly, never only through the search API.
- **`cost_meter.conversation_id` is NOT NULL by necessity.** A nullable PK column breaks `ON CONFLICT DO UPDATE` (SQLite
  treats NULLs as distinct, so every write duplicates). The cross-thread rollup is computed at query time.
- **Reserved ledger rows nothing lists** (`ConversationOrigin::LEDGERS`, hidden by both filters): `quiet_wakes` (v8)
  keeps quiet wakes' spend once their threads are deleted, `about_this` (v15) the card verdicts'. ❌ Never a bare
  `COUNT(*) FROM conversations`. A thread that spent anything is deleted through `discard_conversation_keeping_cost`,
  which folds its cost onto `quiet_wakes` first (`discard_conversation_if_empty` wraps it for a failed wake's thread). `DETAILS.md` § v8, § v15.
- **`content_blocks` is a backend-only column**: it carries the opaque provider reasoning blob, which must NEVER cross
  to the frontend. `StoredMessage` is not a wire type; `../chat/message_view.rs` derives a display `MessageView`.
- **`role = 'event'` rows are UI timeline entries (typed `ConversationEvent`), NEVER transcript content.** The token
  lives outside `AgentRole` so the transcript loader can't feed one to a provider; a new reader of `messages` branches
  on `StoredContent` and decides what an event means. No `text_for_search`. ⚠️ Their limit: an outcome recorded only as
  an event teaches the agent nothing (`../outcomes.rs`). `last_model` (v2) + `last_chat_memory` (v9) power slot-change
  events; ❌ never stamp v3's `last_prompt_budget`, it's the gauge's (`DETAILS.md` § v9).
- **`conversation_cost` sums a thread's cost meter and ANDs `priced`** (any unpriced turn ⇒ `fully_priced = false`), so
  the footer stays honest: local ⇒ free, unpriced ⇒ unknown, never a silent $0. Pricing itself is
  `crate::agent::pricing`.

Depth: `DETAILS.md`.
