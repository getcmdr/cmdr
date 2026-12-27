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
    showRenameRefusal('left', { message: 'The item is gone.' })
    expect(addToastForPane).toHaveBeenCalledWith('left', 'The item is gone.', { level: 'error', timeoutMs: 4000 })
  })

  it('keeps one that names a next step up for 15 seconds at least', () => {
    showRenameRefusal('left', { message: 'Unlock it, then try again.', namesNextStep: true })
    expect(addToastForPane).toHaveBeenCalledWith('left', 'Unlock it, then try again.', {
      level: 'error',
      timeoutMs: 15_000,
    })
  })

  it('leaves time to read what to do about two items under one name', () => {
    const message = renderMutationError({ type: 'sharesItsName', name: 'caf\u00e9.txt' })
    showRenameRefusal('right', { message })
    expect(addToastForPane).toHaveBeenCalledWith('right', message, {
      level: 'error',
      timeoutMs: message.length * 60,
    })
    expect(message.length * 60).toBeGreaterThan(10_000)
  })

  it('gives a Chinese refusal its time too, since each character reads like a word', () => {
    const chinese = '\u8fd9\u4e2a\u6587\u4ef6'.repeat(30)
    showRenameRefusal('left', { message: chinese })
    expect(addToastForPane).toHaveBeenCalledWith('left', chinese, { level: 'error', timeoutMs: 120 * 180 })
  })
})
