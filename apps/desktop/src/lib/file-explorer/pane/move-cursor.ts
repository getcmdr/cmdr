/**
 * `moveCursor`'s body, split out of `DualPaneExplorer.svelte` to keep it under
 * its length cap: pure orchestration logic over a `FilePaneAPI`, so a plain
 * `.ts` helper (not a `*.svelte.ts` factory) — nothing here is `$state` or
 * `$derived`.
 */
import { pluralize } from '#lib/utils/pluralize.js'
import type { McpRowNumber } from '#lib/commands/index.js'
import type { PaneMoveBy } from './active-pane-focus'
import { flushPaneForTool, rowsChanged, settleForTool } from './mcp/pane-flush'
import type { FilePaneAPI } from './types'

export interface MoveCursorDeps {
  getPaneRef: (pane: 'left' | 'right') => FilePaneAPI | undefined
  setFocusedPane: (pane: 'left' | 'right') => void
  /** `deadline`: when the lookup stops trying; omitted, it takes the usual budget. */
  moveCursorByName: (paneRef: FilePaneAPI, name: string, deadline?: number) => Promise<boolean>
  settleFocus: (by: PaneMoveBy) => void
}

/**
 * Move cursor to a specific row or filename: the `move_cursor` tool, and a person's reveals
 * (Go to path, the downloads jump, Go to trash).
 *
 * Throws when the target doesn't exist (filename not in the listing, index out
 * of range, pane unavailable), or when a row number comes from rows the pane no longer shows,
 * which moves nothing, the pane focus included. The `cursor.moveTo` dispatch awaits this, so the
 * exception reaches the MCP adapter's try/catch and the tool reports the real
 * failure instead of a false-positive "OK: Moved cursor".
 */
export async function moveCursorToTarget(
  pane: 'left' | 'right',
  to: McpRowNumber | string,
  by: PaneMoveBy,
  deps: MoveCursorDeps,
) {
  if (typeof to === 'string') deps.setFocusedPane(pane)
  const paneRef = deps.getPaneRef(pane)
  if (!paneRef) throw new Error(`The ${pane} pane is unavailable`)

  // Wait for the pane's current load (if any) to settle before touching
  // the listing. Without this, an MCP-driven `move_cursor` that lands
  // mid-navigation reads the FE's freshly-assigned `listingId` while the
  // backend's listing-cache insert is still in flight, surfacing as
  // gone-listing refusal (`ListingLookupError::Gone`) from `find_file_index`.
  // A tool also waits out a re-sort, whose landing would put the cursor back after the OK.
  let deadline: number | undefined
  // A rename or new folder still to appear would take the cursor away from a tool again.
  const dropPendingCursor = () => {
    if (by === 'tool') paneRef.setPendingCursorName(null)
  }
  if (by === 'tool') {
    deadline = await settleForTool(paneRef, pane)
  } else {
    await paneRef.whenLoadSettles()
  }

  if (typeof to !== 'string') {
    // ❗ In the same turn as the write below: the rows can change across any `await`.
    if (paneRef.getRowState().getRevision() !== to.rowRevision) throw await rowsChanged(paneRef, pane)
    // `setCursorIndex` stores the value unclamped, so range-check first: an
    // out-of-range index would otherwise report a move the tool hadn't made.
    const total = paneRef.getCursorRowCount()
    if (to.index < 0 || to.index >= total) {
      throw new Error(
        `Index ${String(to.index)} is out of range in the ${pane} pane (${String(total)} ${pluralize(total, 'item')})`,
      )
    }
    deps.setFocusedPane(pane)
    dropPendingCursor()
    await paneRef.setCursorIndex(to.index)
  } else {
    dropPendingCursor()
    const found = await deps.moveCursorByName(paneRef, to, deadline)
    if (!found) {
      throw new Error(`"${to}" not found in the ${pane} pane listing`)
    }
  }
  // Re-anchor DOM focus on the explorer so the next keystroke lands in the right
  // dispatcher chain (always for a person; for a tool, unless the person has focus
  // elsewhere). Also makes the awaited completion genuine; `void` swallowed the cursor-set
  // promise and let MCP report `OK` before the cursor was observably positioned.
  deps.settleFocus(by)

  // Flush the new cursor position to the backend's PaneStateStore BEFORE the
  // round-trip replies ok, so a follow-up tool call (move_cursor → copy/move/
  // delete) reads fresh state. Without this, the cursor lives only in FE state
  // until the debounced pane→MCP sync fires; the immediately-following file-op
  // runs `check_operation_has_target` against a stale store (cursor still on
  // `..`) and rejects with "Nothing to copy". This mirrors `select`, which
  // flushes for the same reason (see pane-commands.ts handleMcpSelect*). Not a
  // per-keystroke path — keyboard cursor moves use `setCursorIndex` directly via
  // handleKeyDown, never this exported MCP/search entry.
  // A person's reveal has nobody to tell: their cursor is where they asked.
  if (by === 'tool') await flushPaneForTool(paneRef, pane)
  else await paneRef.syncStateToMcpNow()
}
