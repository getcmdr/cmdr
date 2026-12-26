# Suggestion answers (`agent/suggestion_answers/`)

What the user's answer to a suggestion does: the claim, the operation or saved server it becomes, and what the agent
learns. Proposing is one layer down, in `crates/cmdr-suggested-ops/CLAUDE.md`. Depth: `DETAILS.md`.

## Module map

- `mod.rs`: `approve` / `started` / `give_back` / `reject` / `retire_handled` (thin over the store, plus the metric).
- `bridge/`: a file group's approval: the claim, the executor call, and the decorator writing outcomes back.
- `server/`: a server card's approval (`DETAILS.md` § Approving a server).

## Must-knows

- ❌ **Never add an agent-specific safety behaviour to the execution path** (no auto-skip on collision, no refusing an
  overwrite or an irreversible group): once the user approves, it is as if they started the action
  (`docs/design-principles.md`).
- **The bridge builds an ORDINARY executor call**, through the same routed entry points a click uses, with the default
  config. Its bookkeeping never reaches the filesystem.
- **Reporting flows engine → store, never the reverse.** The decorator wraps the injected sink and writes
  `proposal_ops.status` from the per-source outcomes; the engine's crate can't name `agent::`.
- **The agent hears every answer** (`../outcomes.rs`). A rejection fires in `reject`'s `Rejected` arm, which the
  conditional UPDATE makes once-per-group across restarts; an APPROVAL fires at SETTLE, in the decorator, because
  `approve` is only a claim and a claimed group can still skip every file. ❌ Never move that one, or the approval
  METRIC (`started`, since a refused start gives the group back), to the claim. The thread's "running" line is written
  at the bridge's START and rewritten in place at settle (`DETAILS.md` § What the user's answer teaches the agent).
- **A dismissed dialog is not a rejection.** `cancel_bulk_rename_proposal` passes `RejectSource::DialogDismissed`, so
  nothing is learned and no turn is asked for: that sweep's `conversation_id` is the user's active RAIL thread.
- **The execution binding is a LIVE stat at preflight**, ❌ never the stored snapshot: the two answer different
  questions and only one is about a race (`DETAILS.md`). Fingerprints stay in memory, so a restart re-preflights.
- **Every move of the pending set is announced** (`cmdr_suggested_ops::announce`), an answer's too.
