import { describe, it, expect, vi, beforeEach } from 'vitest'
import { moveCursorToTarget, type MoveCursorDeps } from './move-cursor'
import type { FilePaneAPI } from './types'
import { createBusyFolder } from './listing/busy-folder.test-fixtures'

/** A FilePane stub whose mocks are returned as plain top-level properties
 *  (never read off `ref` itself), so assertions don't trip
 *  `@typescript-eslint/unbound-method` on a typed interface's methods. */
function makePaneRefStub(overrides: Partial<Record<string, ReturnType<typeof vi.fn>>> = {}) {
  const whenLoadSettles = overrides.whenLoadSettles ?? vi.fn().mockResolvedValue(undefined)
  const getCursorRowCount = overrides.getCursorRowCount ?? vi.fn().mockReturnValue(10)
  const setCursorIndex = overrides.setCursorIndex ?? vi.fn().mockResolvedValue(undefined)
  const syncStateToMcpNow = overrides.syncStateToMcpNow ?? vi.fn().mockResolvedValue(true)
  const setPendingCursorName = vi.fn()
  const folder = createBusyFolder({ names: ['a.txt', 'b.txt', 'c.txt'] })
  const ref = {
    getRowState: () => folder.rowState,
    setPendingCursorName,
    whenLoadSettles,
    getCursorRowCount,
    setCursorIndex,
    syncStateToMcpNow,
  } as unknown as FilePaneAPI
  return {
    ref,
    folder,
    setPendingCursorName,
    whenLoadSettles,
    getCursorRowCount,
    setCursorIndex,
    syncStateToMcpNow,
  }
}

function makeDeps(paneRef: FilePaneAPI | undefined) {
  const setFocusedPane = vi.fn()
  const moveCursorByName = vi.fn().mockResolvedValue(true)
  const settleFocus = vi.fn()
  const deps: MoveCursorDeps = { getPaneRef: () => paneRef, setFocusedPane, moveCursorByName, settleFocus }
  return { deps, setFocusedPane, moveCursorByName, settleFocus }
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('moveCursorToTarget', () => {
  it('focuses the pane before anything else', async () => {
    const pane = makePaneRefStub()
    const { deps, setFocusedPane } = makeDeps(pane.ref)
    await moveCursorToTarget('left', 0, 'tool', deps)
    expect(setFocusedPane).toHaveBeenCalledWith('left')
  })

  it('throws when the pane is unavailable', async () => {
    const { deps } = makeDeps(undefined)
    await expect(moveCursorToTarget('left', 0, 'tool', deps)).rejects.toThrow('The left pane is unavailable')
  })

  it('waits for the current load to settle before touching the listing', async () => {
    const pane = makePaneRefStub()
    const { deps } = makeDeps(pane.ref)
    await moveCursorToTarget('left', 0, 'tool', deps)
    expect(pane.whenLoadSettles).toHaveBeenCalled()
  })

  describe('numeric index', () => {
    it('sets the cursor when the index is in range', async () => {
      const pane = makePaneRefStub({ getCursorRowCount: vi.fn().mockReturnValue(5) })
      const { deps } = makeDeps(pane.ref)
      await moveCursorToTarget('left', 3, 'tool', deps)
      expect(pane.setCursorIndex).toHaveBeenCalledWith(3)
    })

    it('throws when the index is out of range against the file-listing count', async () => {
      const pane = makePaneRefStub({ getCursorRowCount: vi.fn().mockReturnValue(5) })
      const { deps } = makeDeps(pane.ref)
      await expect(moveCursorToTarget('left', 5, 'tool', deps)).rejects.toThrow('Index 5 is out of range')
      expect(pane.setCursorIndex).not.toHaveBeenCalled()
    })

    it('reaches a trailing action row: the range is the cursor rows, one past the entries', async () => {
      // Four entry rows plus the kind's trailing row ("Add server…") at index 4.
      const pane = makePaneRefStub({ getCursorRowCount: vi.fn().mockReturnValue(5) })
      const { deps } = makeDeps(pane.ref)
      await moveCursorToTarget('left', 4, 'tool', deps)
      expect(pane.setCursorIndex).toHaveBeenCalledWith(4)
    })

    it('throws on a negative index', async () => {
      const pane = makePaneRefStub({ getCursorRowCount: vi.fn().mockReturnValue(5) })
      const { deps } = makeDeps(pane.ref)
      await expect(moveCursorToTarget('left', -1, 'tool', deps)).rejects.toThrow('Index -1 is out of range')
    })
  })

  describe('filename', () => {
    it('moves to the named entry when found', async () => {
      const pane = makePaneRefStub()
      const { deps, moveCursorByName } = makeDeps(pane.ref)
      await moveCursorToTarget('left', 'report.pdf', 'tool', deps)
      expect(moveCursorByName).toHaveBeenCalledWith(pane.ref, 'report.pdf', expect.any(Number))
    })

    it('throws when the name is not found', async () => {
      const pane = makePaneRefStub()
      const { deps, moveCursorByName } = makeDeps(pane.ref)
      moveCursorByName.mockResolvedValueOnce(false)
      await expect(moveCursorToTarget('left', 'missing.pdf', 'tool', deps)).rejects.toThrow(
        '"missing.pdf" not found in the left pane listing',
      )
    })
  })

  describe('what could move the cursor again after a tool heard OK', () => {
    it('waits out a re-sort, which lands with the cursor it was sent', async () => {
      const pane = makePaneRefStub()
      const { deps } = makeDeps(pane.ref)
      pane.folder.resortFor(60)
      const moved = moveCursorToTarget('left', 1, 'tool', deps)
      await Promise.resolve()
      expect(pane.setCursorIndex).not.toHaveBeenCalled()
      await moved
      expect(pane.folder.rowState.unsettledBy()).not.toContain('viewChange')
      expect(pane.setCursorIndex).toHaveBeenCalledExactlyOnceWith(1)
    })

    it('drops a rename’s or new folder’s cursor still to come, and leaves it when a person reveals a file', async () => {
      const pane = makePaneRefStub()
      const { deps } = makeDeps(pane.ref)
      await moveCursorToTarget('left', 'report.pdf', 'person', deps)
      expect(pane.setPendingCursorName).not.toHaveBeenCalled()
      await moveCursorToTarget('left', 'report.pdf', 'tool', deps)
      expect(pane.setPendingCursorName).toHaveBeenCalledExactlyOnceWith(null)
    })
  })

  it('re-anchors DOM focus and flushes state to MCP after a successful move', async () => {
    const pane = makePaneRefStub()
    const { deps, settleFocus } = makeDeps(pane.ref)
    await moveCursorToTarget('left', 0, 'tool', deps)
    expect(settleFocus).toHaveBeenCalled()
    expect(pane.syncStateToMcpNow).toHaveBeenCalled()
  })

  it('answers a tool with an error when the mirror could not be trusted, and lets a person be', async () => {
    const pane = makePaneRefStub({ syncStateToMcpNow: vi.fn().mockResolvedValue(false) })
    const { deps } = makeDeps(pane.ref)
    await expect(moveCursorToTarget('left', 0, 'tool', deps)).rejects.toThrow()
    await expect(moveCursorToTarget('left', 0, 'person', deps)).resolves.toBeUndefined()
  })
})
