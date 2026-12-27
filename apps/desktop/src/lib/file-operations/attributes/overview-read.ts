/**
 * How the Change attributes dialog reads its selection: a function from a request id to the
 * overview, so the dialog owns WHEN it reads (on mount, cancelled on close) and its opener owns
 * WHAT (the pane's press). The opener binds a pane's press with `overviewReadForPress`.
 */

import { getAttributesSummary, type AttributesSummaryAnswer } from '#lib/tauri-commands/index.js'
import {
  readCursorRow,
  readPressedRows,
  type PressedPane,
  type PressedRows,
} from '#lib/file-explorer/pane/listing/pressed-rows.js'

/**
 * The read's answer: the overview or why there's none (`read` / `failed`), the pane's rows not
 * settling in time (`unsettled`), or nothing to act on (`nothing`: the selection was
 * cleared meanwhile, or the cursor is on `..`).
 */
export type OverviewAnswer = AttributesSummaryAnswer | { kind: 'unsettled' } | { kind: 'nothing' }

/** Reads the selection's overview; `requestId` names it for `cancelAttributesSummary`. */
export type OverviewRead = (requestId: string) => Promise<OverviewAnswer>

/**
 * Which rows the opener read the paths from, so the overview describes the same ones: the pane's
 * `selection`, or its `cursor` row alone, whatever is selected.
 */
export type OverviewScope = 'selection' | 'cursor'

/**
 * The read for a press on `pane` on `volumeId`, through the busy-folder-tolerant
 * `readPressedRows` (or `readCursorRow` for `scope: 'cursor'`). A selection cleared since the
 * opener read it answers `nothing`: the change still goes to those files, so the cursor's file
 * mustn't stand in for them. The dialog words a refusal itself, so nothing is announced.
 */
export function overviewReadForPress(
  pane: PressedPane,
  volumeId: string,
  includeHidden: boolean,
  scope: OverviewScope,
): OverviewRead {
  return async (requestId) => {
    const read = ({ listingId, backendRows, expectedSequence }: PressedRows) =>
      getAttributesSummary(listingId, includeHidden, backendRows, expectedSequence, volumeId, requestId)
    const pressed =
      scope === 'cursor'
        ? await readCursorRow(pane, read, { announce: false })
        : await readPressedRows(pane, read, { cursorFallback: false, announce: false })
    switch (pressed.kind) {
      case 'read':
        return pressed.value
      case 'refused':
        return { kind: 'unsettled' }
      case 'none':
        return { kind: 'nothing' }
    }
  }
}
