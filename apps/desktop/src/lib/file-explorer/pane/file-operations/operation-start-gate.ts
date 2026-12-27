/**
 * The one place a command that would START a file operation is refused, and the one
 * place that refusal is worded.
 *
 * Two gates share it, because they catch different things:
 *
 * - **The entry points** (`file-operation-commands.ts`, `clipboard-operations.ts`,
 *   and `drag-drop-controller.svelte.ts`): a dialog is on screen, so a
 *   confirmation would stack over what the user is reading. Which dialogs count
 *   is declared per dialog in `#lib/ui/dialog-registry.ts`. A DROP counts as an
 *   entry point: the mouse starts an operation like any other actor does.
 * - **The start itself** (`dialog-state.svelte.ts`): the progress slot is taken.
 *   That one has to stand alone whatever the entry points do — the native menu is
 *   OS-side and MCP is a separate actor, and neither passes through this window's
 *   modal state.
 *
 * ❌ Neither gate touches the commands that STEER a running operation. Cancel,
 * pause, resume, rollback, queue, and answering a name clash all keep working with
 * the progress dialog up, which is exactly when a user reaches for them. Search's
 * own "Show all in main window" is navigation, so it keeps working too.
 *
 * The full scope and the reasoning: `DETAILS.md` § "The operation-start gate".
 */

import { emit } from '@tauri-apps/api/event'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { blockingSoftDialog } from '#lib/ui/open-dialogs.svelte.js'
import type { SoftDialogId } from '#lib/ui/dialog-registry.js'
import type { RowsUnsettledBy } from '../listing/pane-row-state'

const log = getAppLogger('fileExplorer')

/** Something is open in the way of a start. */
const BLOCKED_TOAST_ID = 'operation-blocked'
/** The pane's rows never got ready, whatever they were wanted for: reopening the folder fixes both. */
const ROWS_TOAST_ID = 'rows-never-ready'

/**
 * The refusal an agent reads. It says what's in the way and what clears it, so a
 * capable agent recovers in one step instead of retrying into the same wall or
 * waiting out a round-trip timeout.
 *
 * ⚠️ The identity travels as the typed `blockedBy` field beside this sentence,
 * never only inside it: the repo's `no-error-string-match` rule applies to a
 * message an agent parses just as it does to one our own code would. Which is
 * also why the sentence stops at "close it": naming the tool and repeating the id
 * would be a second copy of what `blockedBy` already carries, free to drift.
 */
export function mcpOperationBlockedMessage(blockedBy: SoftDialogId): string {
  return `The ${blockedBy} dialog is open, so nothing new can start. Close it first, then try again.`
}

/**
 * Says the operation isn't starting, to whoever asked: a toast for the person who
 * picked File > Copy, and a failed round-trip for an MCP agent, which beats making
 * it wait out the round-trip budget for silence.
 */
export function announceOperationBlocked(blockedBy: SoftDialogId, mcpRequestId: string | undefined): void {
  log.info('Not starting an operation: the {blockedBy} dialog is in the way', { blockedBy })
  addToast(tString('fileOperations.transferProgress.operationBlockedToast'), {
    level: 'info',
    ...nextStepToast(BLOCKED_TOAST_ID),
  })
  if (mcpRequestId) {
    void emit('mcp-response', {
      requestId: mcpRequestId,
      ok: false,
      blockedBy,
      error: mcpOperationBlockedMessage(blockedBy),
    })
  }
}

/** The conditions that hold the rows because the list itself is changing. */
const LIST_CHANGING: ReadonlySet<RowsUnsettledBy> = new Set([
  'loading',
  'viewChange',
  'operation',
  'diffGap',
  'hiddenMismatch',
])

/** True when something held the rows, and none of it was the list changing. */
function neverGotReady(heldBy: readonly RowsUnsettledBy[]): boolean {
  return heldBy.length > 0 && !heldBy.some((condition) => LIST_CHANGING.has(condition))
}

/** The pane's rows are ready, so nobody has to reopen the folder anymore. */
export function retireRowsRefusal(): void {
  retireNextStepToast(ROWS_TOAST_ID)
}

/**
 * Says an operation isn't starting because the source pane's rows aren't the ones its
 * selection was made in: they didn't settle in time (a reload or resort still landing, or
 * an operation still running from that pane), or they moved under the press (a watcher
 * insert renumbered them, and the backend refused the old row numbers as `changed`).
 * Either way the selection can't be read safely. Shared by F5/F6, delete, the clipboard,
 * and drag. Same two audiences as `announceOperationBlocked`: a toast for the person who
 * pressed the key, a failed round-trip for an MCP agent. Nothing is in the way that the
 * agent could close, so there's no `blockedBy`.
 *
 * `heldBy` is what the pane's row state named as holding the rows when the wait gave up
 * (`PaneRowState.unsettledBy`). The log names it: without it, a refusal with an idle backend
 * can't be told apart from one under real churn (ERR-VC6Q7). It also picks the words. Empty
 * (the rows moved) or any condition that changes the list says "still updating"; otherwise
 * nothing was changing and the pane never got ready, so a louder toast says to reopen the
 * folder (which resets the row state). ERR-MESYQ / ERR-PFSCE read "still updating" on two
 * idle two-file folders and called it inappropriate.
 */
export function announceRowsStillSettling(
  mcpRequestId: string | undefined,
  heldBy: readonly RowsUnsettledBy[] = [],
): void {
  log.info("Not starting: the source pane's rows moved or didn't settle in time (held by: {heldBy})", {
    heldBy: heldBy.length > 0 ? heldBy.join(', ') : 'nothing; the rows moved',
  })
  if (neverGotReady(heldBy)) {
    addToast(tString('fileOperations.transferProgress.rowsNeverReadyToast'), {
      level: 'warn',
      ...nextStepToast(ROWS_TOAST_ID),
    })
  } else {
    addToast(tString('fileOperations.transferProgress.rowsStillSettlingToast'), { level: 'info' })
  }
  if (mcpRequestId) {
    void emit('mcp-response', {
      requestId: mcpRequestId,
      ok: false,
      error: neverGotReady(heldBy)
        ? "The source pane's list didn't get ready in time, so nothing started. Navigate the pane away and back, then try again."
        : 'The source pane is still updating, so nothing started. Try again in a moment.',
    })
  }
}

/**
 * The same news for a press that only SELECTS (select all, invert, select the same kind): nobody
 * asked for anything to start, so it says the selection didn't change (#2285). `heldBy` picks the
 * words as in `announceRowsStillSettling`.
 */
export function announceSelectionUnchanged(heldBy: readonly RowsUnsettledBy[] = []): void {
  log.info("Not selecting: the pane's rows moved or didn't settle in time (held by: {heldBy})", {
    heldBy: heldBy.length > 0 ? heldBy.join(', ') : 'nothing; the rows moved',
  })
  if (neverGotReady(heldBy)) {
    addToast(tString('fileExplorer.selection.neverReadyToast'), {
      level: 'warn',
      ...nextStepToast(ROWS_TOAST_ID),
    })
  } else {
    addToast(tString('fileExplorer.selection.stillUpdatingToast'), { level: 'info' })
  }
}

/**
 * The entry-point gate: refuses and announces when a dialog is on screen, and
 * returns whether the caller should stop.
 *
 * The MCP tools are refused in Rust before they ever reach the frontend
 * (`crates/cmdr-tools/src/actions/mod.rs::refuse_while_dialog_blocks`), so in practice this catches
 * the native menu, whose items stay clickable whatever is on screen.
 */
export function operationStartIsBlocked(mcpRequestId?: string): boolean {
  const blockedBy = blockingSoftDialog()
  if (!blockedBy) {
    retireNextStepToast(BLOCKED_TOAST_ID)
    return false
  }
  announceOperationBlocked(blockedBy, mcpRequestId)
  return true
}

/**
 * Runs what opens a dialog for an MCP tool and answers its round trip: `ok` once
 * the dialog is showing, else a failure, so a press that went nowhere never leaves
 * the tool waiting out its budget. Whoever refused first (the start gate, the row
 * wait, `refuseOpening`) has already answered, and the tool takes the first answer
 * for a request. With no round trip, it only runs `open`.
 */
export async function answeringDialogOpen(
  mcpRequestId: string | undefined,
  open: () => Promise<boolean> | boolean,
): Promise<void> {
  if (mcpRequestId === undefined) {
    await open()
    return
  }
  try {
    const opened = await open()
    await emit(
      'mcp-response',
      opened
        ? { requestId: mcpRequestId, ok: true }
        : {
            requestId: mcpRequestId,
            ok: false,
            refusal: 'nothingOpened',
            error: 'Nothing opened: the pane has nothing to act on right now.',
          },
    )
  } catch (e) {
    const error = e instanceof Error ? e.message : String(e)
    await emit('mcp-response', { requestId: mcpRequestId, ok: false, error })
  }
}

/**
 * Says why a dialog won't open: an MCP caller hears it typed on its round trip, and
 * no alert goes up over what the person is doing; a person gets `tellPerson`.
 */
export function refuseOpening(
  mcpRequestId: string | undefined,
  refusal: { kind: 'readOnly' | 'destination' | 'source' | 'homeFolder'; message: string },
  tellPerson: () => void,
): void {
  if (mcpRequestId === undefined) {
    tellPerson()
    return
  }
  log.info('Not opening a dialog for an MCP tool: {kind}', { kind: refusal.kind })
  void emit('mcp-response', { requestId: mcpRequestId, ok: false, refusal: refusal.kind, error: refusal.message })
}
