import { TypedRefusal } from '../file-operations/typed-refusal'
import { rowSettleDeadline, viewChangeLanded } from '../listing/settled-rows'
import type { FilePaneAPI } from '../types'

/**
 * How long after a tool's call reached the pane it may still move the selection or the cursor. Inside
 * the 5 s its caller waits: a write after that would land with nobody told.
 */
const TOOL_WRITE_BUDGET_MS = 4500

/** The refusal a tool answers when nobody can say which files the pane's row numbers mean. */
export function rowsUnsettled(message: string): TypedRefusal {
  return new TypedRefusal('rowsUnsettled', message)
}

/**
 * The refusal for a row number read off rows the pane no longer shows: it may be another file by now.
 * Mirrors the pane first, so the state the agent reads next has the rows and revision of now.
 */
export async function rowsChanged(paneRef: FilePaneAPI, pane: 'left' | 'right'): Promise<TypedRefusal> {
  await paneRef.syncStateToMcpNow()
  return new TypedRefusal(
    'rowsChanged',
    `The ${pane} pane's rows changed since you read them, so a row number may be another file now, and nothing happened. Read cmdr://state again and use the row numbers and rowRevision it shows, or name the file instead.`,
  )
}

/** The refusal when the rows never held still long enough to mirror. */
export function mirrorUnchecked(pane: 'left' | 'right'): TypedRefusal {
  return rowsUnsettled(
    `The ${pane} pane's rows kept changing, so Cmdr can't tell for certain which files its selection and cursor are on. Read cmdr://state before you act on them, or try again in a moment.`,
  )
}

/**
 * Pushes the pane's state for the tool calls that follow, and throws when the push couldn't pair
 * the selection and cursor with their own rows: the next tool would act on the neighbors.
 */
export async function flushPaneForTool(paneRef: FilePaneAPI, pane: 'left' | 'right'): Promise<void> {
  if (!(await paneRef.syncStateToMcpNow())) throw mirrorUnchecked(pane)
}

/**
 * Before a tool writes a pane's selection or cursor: waits out the load and any re-sort in flight,
 * and answers the time until which it may write. Throws, with nothing written, when they outlast it.
 */
export async function settleForTool(paneRef: FilePaneAPI, pane: 'left' | 'right'): Promise<number> {
  const giveUpAt = Date.now() + TOOL_WRITE_BUDGET_MS
  let timer: ReturnType<typeof setTimeout> | undefined
  const loaded = await Promise.race([
    paneRef.whenLoadSettles().then(() => true),
    new Promise<false>((resolve) => {
      timer = setTimeout(() => {
        resolve(false)
      }, TOOL_WRITE_BUDGET_MS)
    }),
  ]).finally(() => {
    clearTimeout(timer)
  })
  if (!loaded)
    throw rowsUnsettled(`The ${pane} pane is still loading, so nothing changed. Try again once it has loaded.`)
  const deadline = Math.min(giveUpAt, rowSettleDeadline())
  if (!(await viewChangeLanded(paneRef.getRowState(), deadline))) {
    throw rowsUnsettled(`The ${pane} pane is still re-sorting or filtering, so nothing changed. Try again in a moment.`)
  }
  return deadline
}
