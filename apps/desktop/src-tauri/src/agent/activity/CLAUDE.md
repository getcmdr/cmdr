# Activity view backend (`agent/activity/`)

What Ask Cmdr and outside clients decided, read, and wrote, as one newest-first list (#198). One surface over the stores
that already keep a record (the proposal spine, the operation log, the security log) plus `agent_activity` (`main.db`
v17) for the three gaps: content reads, memory writes, quiet wakes. Depth: `DETAILS.md`.

## Module map

- `record.rs`: the write sites' logic (`note_agent_call` from the turn loop, `note_quiet_wake` from the wake).
- `page.rs`: the merged keyset-paged read over all four stores, pure over connections and the security log's lines.
- `wire.rs`: the IPC shapes and the `activity-changed` event. `mod.rs`: `announce`, `start` (event wiring, the prune).
- The table's SQL: `../store/activity.rs`. The window's one read: `get_activity_page`
  (`commands/agent/activity.rs`), which opens the stores and names one that won't open. The window itself:
  `apps/desktop/src/lib/activity/CLAUDE.md`.

## Must-knows

- ❌ **Never copy another store's rows into `agent_activity`.** File changes, proposals, and consent already have homes;
  the page merges them where they live. A new kind belongs here only when no store records it.
- ❌ **No file content, ever.** A read row names the paths (first 50, plus the count), the tool, and where the text went
  (`TextReach`). A memory row names the file, never what it says.
- ❌ **A quiet wake's reason lives in its row and nowhere else**: never in `cmdr.log`, which ships in error reports.
- **Rows record what actually ran** (`call.effective()`), so a `use_tool` call records the tool it named.
- **The order is `(at_ms, store, id)` descending**, with `ActivityStore`'s variant order as the tie rank. Reordering the
  variants changes paging; `Bound::for_store` turns a cursor into each store's keyset bound.
- **A store that won't open is named in `unavailable`**, never a failed page and never a silently shorter history.
- **Outside clients**: the row shape names them (`ActivityActor::OutsideClient` + `client_name`); recording their reads
  is #1213's work, through the same table.
