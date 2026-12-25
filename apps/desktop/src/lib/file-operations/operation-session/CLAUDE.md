# Operation sessions

One session per operation per window, bound to an `operationId`: it reads the window's fan-out and says what the
operation is now plus what you can do to it. Views bind and command through it; zero views is ordinary.

## Module map

- `operation-event-fanout.ts` demultiplexes ten broadcast streams; `operation-session.svelte.ts` +
  `operation-session-commands.svelte.ts` hold the read state and the five commands,
  `operation-session-compare.svelte.ts` a clash's comparison; `operation-session-registry.ts` refcounts them,
  `bind-operation-session.svelte.ts` attaches a view, `window-operation-sessions.svelte.ts` is this window's instance.
  DETAILS § File map.

## Must-knows

- **Two views of one operation share ONE session** (stateful smoothers diverge when started apart). Bind with
  `bindOperationSession`, ❌ never `createOperationSession`, and on the id VALUE, ❌ never the row holding it: rows are
  rebuilt each `operations-changed` tick, and re-acquiring restarts the smoother mid-transfer.
- **Claim → flush → go live is ONE sync block**; ❌ no `await` in it, or an older sample lands after a newer one and
  corrupts the smoother. DETAILS § "The three rules".
- **Settle comes from the terminal EVENTS, ❌ never from leaving the snapshot** (completed, cancelled, and never-existed
  all look "removed"). The seeding miss is the one exception: `outcome: 'gone'`. Leaving the snapshot is its own,
  separate answer, `leftRegistry`: membership, ❌ never an ending, for the operation-log reversal, which emits no
  terminal event at all. DETAILS § "Leaving the registry".
- **The fan-out BUFFERS what `queue/operations-store.svelte.ts` DROPS**, bounded on purpose: newest event of each kind
  per unclaimed id, plus the newest tick of each live one. ❌ Not a gate, ❌ not a log. DETAILS § "The buffer's bound".
- **An operation's ending replays to EVERY session that attaches**, not only the first: the corner chip routinely claims
  an id before the progress dialog does, and a dialog that missed `write-complete` closed a finished copy as cancelled.
  DETAILS § "How an operation ended".
- **Render `bytesPerSecondDisplay` / `filesPerSecondDisplay` / `etaSecondsDisplay`, ❌ never a rate or ETA off the raw
  tick**: every rate goes `null` while a person decides (the SCAN's two included) or a dropped server is awaited, the
  ETA survives that wait. At a standstill all three go, `fadedNumbers` holding what fades out (`speed-freshness.ts`).
  DETAILS § "Read surface".
- **❌ No `$derived` in a session** (it outlives the view that created it). Compose in the getter.
- **A scanning operation reads as live and counting, never 0%**: totals stay 0, so branch on `phase === 'scanning'`.
- **Every phase change resets ETA history.** Compression source bytes and transfer output bytes are different workloads;
  finishing phases carry zero totals and therefore expose no ETA. Pinned across all four compression phases.
- **No command throws, and each says whether it landed**: `false` or a `null` verdict means nothing was sent, so leave
  the screen alone. `togglePause` steers by the snapshot's `LifecycleStatus` it already holds, never a round trip;
  cancel goes through the MANAGER, rollback through the write op.
- **An answer NAMES its clash**: `resolveConflict(conflictId, …)` releases THAT clash only, and so does the
  `conflictResolved` delivery, which is how a clash answered by ANOTHER surface (or by an agent over MCP) stops being
  shown here. ❌ Never clear on "an answer came back", never privilege one surface, never refuse a clash this session
  hasn't seen. DETAILS § "Answering a clash is a delegation".
- **A conflict id is unique only within its operation.** Anything kept per clash across operations (a verdict, armed
  keys) keys on both ids, and `conflictCompare` may name a clash already answered. DETAILS § "A clash's comparison".

Everything else: `DETAILS.md`. Read it before any non-trivial work here.
