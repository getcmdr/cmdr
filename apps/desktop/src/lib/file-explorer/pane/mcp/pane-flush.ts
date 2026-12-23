import type { FilePaneAPI } from '../types'

/** What a tool answers when the pane's rows never held still long enough to mirror. */
export function rowsKeptChangingMessage(pane: 'left' | 'right'): string {
  return `The ${pane} pane's rows kept changing, so Cmdr can't tell for certain which files its selection and cursor are on. Read cmdr://state before you act on them, or try again in a moment.`
}

/**
 * Pushes the pane's state for the tool calls that follow, and throws when the push couldn't pair
 * the selection and cursor with their own rows: the next tool would act on the neighbors.
 */
export async function flushPaneForTool(paneRef: FilePaneAPI, pane: 'left' | 'right'): Promise<void> {
  if (!(await paneRef.syncStateToMcpNow())) throw new Error(rowsKeptChangingMessage(pane))
}
