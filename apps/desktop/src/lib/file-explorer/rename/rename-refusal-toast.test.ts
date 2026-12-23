import { beforeEach, describe, expect, it, vi } from 'vitest'

const { addToastForPane } = vi.hoisted(() => ({ addToastForPane: vi.fn() }))
vi.mock('#lib/ui/toast/index.js', () => ({ addToastForPane }))

import { renderMutationError } from '#lib/file-operations/mutation-error-messages.js'
import { showRenameRefusal } from './rename-refusal-toast'

describe('showRenameRefusal', () => {
  beforeEach(() => {
    addToastForPane.mockClear()
  })

  it('keeps a short refusal up for the usual time', () => {
    showRenameRefusal('left', 'This item is locked.')
    expect(addToastForPane).toHaveBeenCalledWith('left', 'This item is locked.', { level: 'error', timeoutMs: 4000 })
  })

  it('leaves time to read what to do about two items under one name', () => {
    const message = renderMutationError({ type: 'sharesItsName', name: 'caf\u00e9.txt' })
    showRenameRefusal('right', message)
    expect(addToastForPane).toHaveBeenCalledWith('right', message, {
      level: 'error',
      timeoutMs: message.length * 60,
    })
    expect(message.length * 60).toBeGreaterThan(10_000)
  })
})
