# cmdr-main-db

`main.db`: the durable database `agent/`, `tools/`, and `ai/` share, a peer to `operation-log.db` in the app data dir
(agent decisions D1/D3). This crate holds what more than one of them needs, and can name none of the three
(`index-crate-isolation`). SQL only the assistant runs (conversations, search, spend, the wake inbox) is
`apps/desktop/src-tauri/src/agent/store/CLAUDE.md`'s.

## Module map

- `lib.rs`: `AgentDb` (the managed handle), `AgentStore` (the schema lifecycle), `AgentStoreError`.
- `migrations.rs`: the forward-migration ladder for EVERY table, the assistant's included. Mirrors
  `crates/cmdr-operation-log/src/store/migrations.rs`.
- `connection.rs`: WAL/auto-vacuum pragmas; write connections run the ladder, no custom collation.
- `consent.rs`: `meta` consent records: "Allow cloud AI" (`apps/desktop/src-tauri/src/ai/cloud_consent.rs`'s) and Ask
  Cmdr's read-only legacy one. `switch.rs`: Ask Cmdr's switch, as the gates read it.
- `testing.rs` (behind `testing`): what a consumer's tests take.
- `types.rs`: the token enums (`token_enum!`), `ProposalDecision`, and `TurnOrigin`.
- `proposals/`: the sweep / group / op spine and the claim transaction: `proposals/CLAUDE.md`. A producer's per-op
  sidecar lives with that producer (`proposal_rename_evidence`), never as `proposal_ops` columns; only a server group's
  draft (v13) is the spine's own.

## Must-knows

- **What the app decides arrives as an argument**: how an unparseable file is set aside (`AgentStore::open`; the app
  opens through `agent::store::open_main_db`), and whether a route serves a path (`WritableDestination::new`).
- The public surface is capped; argue a raise in `DETAILS.md` first.
- **The ladder is DURABLE and MIGRATES; it never delete-and-recreates on a version bump.** Same discipline as the
  operation log: append a `Migration`, NEVER edit or renumber a shipped step; refuse a downgrade; set aside and recreate
  ONLY an unparseable file (the typed `NotADatabase`/`DatabaseCorrupt` code, never a string).
- **FTS5 needs NO rusqlite feature**: the `bundled` SQLite compiles it in. `fresh_open_builds_current_schema` guards it
  by MATCHing the empty index.
- **Consent lives in `meta`, not a preference.** A partial or absent record reads as no consent: gates fail CLOSED.
- **A renamed token or `ProposalDecision` field changes data already on disk.** Renaming a variant is free.

Depth: `DETAILS.md`.
