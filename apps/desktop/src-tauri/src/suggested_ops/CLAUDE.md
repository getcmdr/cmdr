# Suggested ops, the app's half (`suggested_ops/`)

What `crates/cmdr-suggested-ops/` (proposing over `main.db`'s spine: `crates/cmdr-suggested-ops/CLAUDE.md`) needs of the
running app. ❌ It names neither `tools` nor `agent`, which both sit above it. Depth: `DETAILS.md`.

## Module map

- `mod.rs`: `connect` (once, at launch), `drive_index` (the app's index and mount roots), and `source_runs_as` (the
  volume registry behind `runs_as`).
- `changed.rs`: the `suggestions-changed` event. `analytics.rs`: the three analytics events.
- `server/`: the saved servers a card is checked against, and the card's fields.

## Must-knows

- **Connect before anything can propose**: a proposal made earlier counts nowhere and reaches no window (`tests.rs`).
- **Analytics carry a verb and a bucketed count**, ❌ never a path, filename, rationale, or selector pattern: those are
  the user's own data, and they stay local. The event carries counts and ids only, for the same reason.
- **The server checks run twice, through the same functions**: when `propose_server` stages a card, and when the user
  approves it. ❌ No second copy, or the two could disagree about what's saved already.

The review dialog: `apps/desktop/src/lib/suggested-ops/CLAUDE.md`. What the user's answer does:
`../agent/suggestion_answers/CLAUDE.md`.
