/** Which move's dialog says that pasting again moves the rest (#2670). */

import { describe, expect, it, vi } from 'vitest'

let tell: (left: { operationId: string }) => void = () => {}
vi.mock('#lib/tauri-commands/index.js', () => ({
  onCutRestLeft: (handler: typeof tell) => {
    tell = handler
    return Promise.resolve(() => {})
  },
}))

import { leftRestOfCut, startCutRestListener } from './cut-rest.svelte'

describe('leftRestOfCut', () => {
  it('is true for the move the backend named last, and no other', async () => {
    await startCutRestListener()
    expect(leftRestOfCut('op-1')).toBe(false)
    expect(leftRestOfCut(null)).toBe(false)
    tell({ operationId: 'op-1' })
    expect(leftRestOfCut('op-1')).toBe(true)
    expect(leftRestOfCut('op-2')).toBe(false)
    tell({ operationId: 'op-2' })
    expect(leftRestOfCut('op-1')).toBe(false)
  })
})
