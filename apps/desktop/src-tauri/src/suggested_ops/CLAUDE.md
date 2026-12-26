# Suggested ops (`suggested_ops/`)

The service over the proposal spine for whoever PROPOSES: `tools/`'s propose tools, for Ask Cmdr and outside clients
alike. ❌ It names neither `tools` nor `agent`. The rows, the lifecycle machine, and the claim transaction are
`crates/cmdr-main-db/src/proposals/CLAUDE.md`'s; what the user's answer does is `../agent/suggestion_answers/CLAUDE.md`'s. Depth:
`DETAILS.md`.

## Module map

- `mod.rs`: `propose` / `add_group` / `repropose` (thin over the store, plus the metric) and selectors.
- `selector.rs`: `OpSelector`, the `SelectorIndex` seam, and `DriveIndex`, the drive-index resolver.
- `facts.rs`: the review's facts. `server/`: the saved servers a card is checked against, and the card's fields.
- `analytics.rs`: the three analytics events. `changed.rs`: the pending set moved.

## Must-knows

- **We do not trust the agent.** A suggestion can be formally valid and factually hallucinated, and we can never know
  which, so the job is to lay it all out for the user to decide. Put the effort into disclosure, ❌ never into safety
  behaviour on the execution path (`../agent/suggestion_answers/CLAUDE.md`).
- **A selector resolves ONCE, at creation, against the drive INDEX**, never at approval (a test counts the calls):
  that's what makes "what the user saw is what runs" true. ❌ Never by walking the filesystem: a walk blocks on a dead
  mount and reads ground the user never consented to index.
- **The matcher is `search::matcher::CompiledQuery`.** ❌ Never re-derive glob translation or case folding here: that
  fork is how a selector and the search box would disagree about the same `*.dmg`.
- **A refusal is not an empty list.** `SelectorRefusal::NotIndexed` says "I can't see that drive", a different answer
  from "nothing matched". Branch on the variant.
- **Analytics carry a verb and a bucketed count**, ❌ never a path, filename, rationale, or selector pattern: those
  are the user's own data, and they stay local.
- **Every path that moves the pending set announces it** (`changed.rs`), so surfaces subscribe rather than poll. An
  amend emits no ANALYTICS (one decision, counted once) but still announces.
- **Symlinks are skipped during resolution**: their indexed size and date describe the LINK, not the file.

The review dialog: `apps/desktop/src/lib/suggested-ops/CLAUDE.md`. What wakes the agent: `../agent/wake/CLAUDE.md`.
