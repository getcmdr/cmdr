/**
 * The dialog's read for a press: it reads the pane's selection, or its cursor row alone (no announcement),
 * through `getAttributesSummary` with the dialog's request id, passes the read's answer through,
 * and maps a press that never settled or had nothing to act on to the dialog's own answers.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { AttributesOverview } from '#lib/ipc/bindings.js'
import type {
  PressedPane,
  PressedRead,
  PressedRows,
  PressOptions,
} from '#lib/file-explorer/pane/listing/pressed-rows.js'
import type { AttributesSummaryAnswer } from '#lib/tauri-commands/index.js'

const mocks = vi.hoisted(() => ({
  pressed: null as PressedRead<unknown> | null,
  rows: { listingId: 'listing-1', backendRows: [4, 9], expectedSequence: 17 },
  options: null as PressOptions | null,
  cursorReads: 0,
  getAttributesSummary: vi.fn(),
}))

vi.mock('#lib/file-explorer/pane/listing/pressed-rows.js', () => ({
  readPressedRows: async (_pane: unknown, read: (rows: PressedRows) => Promise<unknown>, options: PressOptions) => {
    mocks.options = options
    if (mocks.pressed) return mocks.pressed
    return { kind: 'read', value: await read(mocks.rows), onSelection: true }
  },
  readCursorRow: async (_pane: unknown, read: (rows: PressedRows) => Promise<unknown>, options: PressOptions) => {
    mocks.options = options
    mocks.cursorReads += 1
    return { kind: 'read', value: await read({ ...mocks.rows, backendRows: [3] }), onSelection: false }
  },
}))
vi.mock('#lib/tauri-commands/index.js', () => ({ getAttributesSummary: mocks.getAttributesSummary }))

import { overviewReadForPress } from './overview-read'

const pane = {} as PressedPane

beforeEach(() => {
  mocks.pressed = null
  mocks.options = null
  mocks.cursorReads = 0
  mocks.getAttributesSummary.mockReset()
})

describe('overviewReadForPress', () => {
  it('reads the selected rows on the volume, under the request id, words-free', async () => {
    const answer: AttributesSummaryAnswer = { kind: 'read', overview: { onlyName: null } as AttributesOverview }
    mocks.getAttributesSummary.mockResolvedValue(answer)

    const read = overviewReadForPress(pane, 'root', false, 'selection')
    expect(await read('req-7')).toBe(answer)
    expect(mocks.getAttributesSummary).toHaveBeenCalledWith('listing-1', false, [4, 9], 17, 'root', 'req-7')
    // ❌ No cursor row: the change goes to the selection the opener read, cleared since or not.
    expect(mocks.options).toEqual({ cursorFallback: false, announce: false })
  })

  it.each([{ type: 'timedOut' as const }, { type: 'cancelled' as const }, { type: 'volumeGone' as const }])(
    'passes a $type read through for the dialog to word',
    async (failure) => {
      mocks.getAttributesSummary.mockResolvedValue({ kind: 'failed', failure })
      expect(await overviewReadForPress(pane, 'root', true, 'selection')('req-1')).toEqual({ kind: 'failed', failure })
    },
  )

  it('answers unsettled when the rows never settled', async () => {
    mocks.pressed = { kind: 'refused' }
    expect(await overviewReadForPress(pane, 'root', true, 'selection')('req-1')).toEqual({ kind: 'unsettled' })
    expect(mocks.getAttributesSummary).not.toHaveBeenCalled()
  })

  it('answers nothing when there was nothing to act on (the selection cleared since)', async () => {
    mocks.pressed = { kind: 'none' }
    expect(await overviewReadForPress(pane, 'root', true, 'selection')('req-1')).toEqual({ kind: 'nothing' })
  })

  it('reads the cursor row alone for a press about one item, whatever is selected', async () => {
    mocks.getAttributesSummary.mockResolvedValue({ kind: 'read', overview: { onlyName: null } })

    await overviewReadForPress(pane, 'root', false, 'cursor')('req-3')
    expect(mocks.cursorReads).toBe(1)
    expect(mocks.getAttributesSummary).toHaveBeenCalledWith('listing-1', false, [3], 17, 'root', 'req-3')
    expect(mocks.options).toEqual({ announce: false })
  })
})
