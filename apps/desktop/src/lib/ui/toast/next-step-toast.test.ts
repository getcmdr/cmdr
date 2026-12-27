/** Toasts that name a next step: they stay 15 seconds, and go once the thing worked (#2525). */

import { beforeEach, describe, expect, it } from 'vitest'
import { nextStepToast, retireNextStepToast } from './next-step-toast'
import { addToast, clearAllToasts, getToasts } from './toast-store.svelte'

beforeEach(() => {
  clearAllToasts()
})

describe('nextStepToast', () => {
  it('stays 15 seconds, while every other toast keeps its four', () => {
    addToast('Close that app, then try again.', { level: 'error', ...nextStepToast('eject') })
    addToast('Copied.')
    expect(getToasts().map((toast) => toast.timeoutMs)).toEqual([15_000, 4000])
  })

  it('gives way to the next word on the same thing, which goes back to four seconds', () => {
    addToast('Select fewer, then try again.', nextStepToast('open'))
    addToast('Opening 3 files…', { id: 'open' })
    expect(getToasts()).toMatchObject([{ content: 'Opening 3 files…', timeoutMs: 4000 }])
  })
})

describe('retireNextStepToast', () => {
  it('takes the message down, and leaves the others', () => {
    addToast('Close that app, then try again.', nextStepToast('eject:a'))
    addToast('Close that app, then try again.', nextStepToast('eject:b'))
    retireNextStepToast('eject:a')
    expect(getToasts().map((toast) => toast.id)).toEqual(['eject:b'])
  })

  it('leaves a toast that waits for the person, even under the same id', () => {
    addToast('Want a different editor next time?', { id: 'editor', dismissal: 'persistent' })
    retireNextStepToast('editor')
    expect(getToasts()).toHaveLength(1)
  })
})
