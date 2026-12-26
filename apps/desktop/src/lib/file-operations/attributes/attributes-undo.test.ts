import { describe, it, expect, beforeAll, afterAll, vi, beforeEach } from 'vitest'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import type { UndoReport } from '#lib/ipc/bindings.js'

const ipc = vi.hoisted(() => ({ undoOperations: vi.fn() }))
vi.mock('#lib/tauri-commands/index.js', () => ({ undoOperations: ipc.undoOperations }))
const toasts = vi.hoisted(() => ({ addToast: vi.fn(), dismissToast: vi.fn() }))
vi.mock('#lib/ui/toast/index.js', () => toasts)

import { attributesUndoMessage, runAttributesUndo } from './attributes-undo'

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})
beforeEach(() => {
  vi.clearAllMocks()
})

function report(restored: number, skipped: number, refused = false): UndoReport {
  return {
    restored,
    skipped,
    operations: [
      {
        operationId: 'op-1',
        restored,
        skipped,
        skips: [],
        stoppedEarly: false,
        finalState: null,
        refusal: refused ? { type: 'alreadyRolledBack' } : null,
      },
    ] as unknown as UndoReport['operations'],
  }
}

describe('attributesUndoMessage', () => {
  it('says how many items got their attributes back', () => {
    expect(attributesUndoMessage(report(3, 0))).toEqual({
      message: 'Put back the attributes of 3 items.',
      level: 'success',
    })
  })

  it('says which stayed because they changed since, never as a clean success', () => {
    expect(attributesUndoMessage(report(2, 1))).toEqual({
      message: 'Put back the attributes of 2 items. 1 item changed since, so Cmdr left it as it is.',
      level: 'info',
    })
  })

  // #2528: it read as a success, with more items still changed.
  it('says an undo stopped before the last item, and is never a clean success', () => {
    const stopped = (restored: number) => {
      const undone = report(restored, 0)
      undone.operations[0].stoppedEarly = true
      return attributesUndoMessage(undone)
    }
    expect(stopped(2)).toEqual({
      message: 'Put back the attributes of 2 items. The undo stopped early. You can finish it from the operation log.',
      level: 'info',
    })
    expect(stopped(0)).toEqual({
      message: 'The undo stopped early. You can finish it from the operation log.',
      level: 'info',
    })
  })

  it('says there was nothing to put back', () => {
    expect(attributesUndoMessage(report(0, 0)).message).toBe('There’s nothing left to put back.')
  })
})

describe('runAttributesUndo', () => {
  it('undoes the operation and toasts what came back', async () => {
    ipc.undoOperations.mockResolvedValue(report(2, 0))

    await runAttributesUndo('op-1')

    expect(ipc.undoOperations).toHaveBeenCalledWith(['op-1'])
    expect(toasts.addToast).toHaveBeenLastCalledWith('Put back the attributes of 2 items.', {
      level: 'success',
      timeoutMs: 7000,
    })
  })

  it('says nothing came back when the undo refuses', async () => {
    ipc.undoOperations.mockRejectedValue(new Error('engine not ready'))

    await runAttributesUndo('op-1')

    expect(toasts.addToast).toHaveBeenLastCalledWith('There’s nothing left to put back.', {
      level: 'info',
      timeoutMs: 7000,
    })
  })
})
