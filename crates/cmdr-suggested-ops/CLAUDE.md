# cmdr-suggested-ops

The service over the proposal spine for whoever PROPOSES: the app's propose tools, for Ask Cmdr and outside clients
alike. It can name neither `tools` nor `agent` (`index-crate-isolation`). The rows, the lifecycle machine, and the claim
transaction are `crates/cmdr-main-db/src/proposals/CLAUDE.md`'s; what the user's answer does is
`apps/desktop/src-tauri/src/agent/suggestion_answers/CLAUDE.md`'s; the metric, the event, and reading the saved servers
are `apps/desktop/src-tauri/src/suggested_ops/CLAUDE.md`'s. Depth: `DETAILS.md`.

## Module map

- `lib.rs`: `propose` / `add_group` / `repropose` (thin over the store, plus what they report) and selectors.
- `selector.rs`: `OpSelector`, the `SelectorIndex` seam, and `DriveIndex`, the drive-index resolver.
- `facts.rs`: a source's stat, bounded per volume, and what a group would run as (`runs_as`).
- `changed.rs`: `announce`, the pending set moved. `host.rs`: `connect`, what the host does about it. `pending_move.rs`:
  the shape both name, apart so they don't form a module cycle.
- `server/`: where a server card lands among what's saved (`placement.rs`), and the card's fields (`card.rs`), over
  `SavedServers`, the facts the app reads from its stores.
- `testing.rs` (behind `testing`): the counting fake index.

## Must-knows

- **What the app decides is handed in** (`DETAILS.md` § The boundary). The public surface is capped; argue a raise
  there.
- **We do not trust the agent.** A suggestion can be formally valid and factually hallucinated, and we can never know
  which, so the job is to lay it all out for the user to decide. Put the effort into disclosure, ❌ never into safety
  behaviour on the execution path (`apps/desktop/src-tauri/src/agent/suggestion_answers/CLAUDE.md`).
- **A selector resolves ONCE, at creation, against the drive INDEX**, never at approval (a test counts the calls):
  that's what makes "what the user saw is what runs" true. ❌ Never by walking the filesystem: a walk blocks on a dead
  mount and reads ground the user never consented to index.
- **The matcher is `cmdr_search::matcher::CompiledQuery`.** ❌ Never re-derive glob translation or case folding here:
  that fork is how a selector and the search box would disagree about the same `*.dmg`.
- **A refusal is not an empty list.** `SelectorRefusal::NotIndexed` says "I can't see that drive", a different answer
  from "nothing matched". Branch on the variant.
- **Every path that moves the pending set announces it** (`changed.rs`), so surfaces subscribe rather than poll. An
  amend emits no ANALYTICS (one decision, counted once) but still announces.
- **The server checks run twice, through the same functions**: when `propose_server` stages a card, and when the user
  approves it. ❌ No second copy, or the two could disagree about what's saved already.
- **Symlinks are skipped during resolution**: their indexed size and date describe the LINK, not the file.

The review dialog: `apps/desktop/src/lib/suggested-ops/CLAUDE.md`. What wakes the agent:
`apps/desktop/src-tauri/src/agent/wake/CLAUDE.md`.
