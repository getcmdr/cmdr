/** Tier 3 a11y test for the compare window's byte pane. */
import { describe, expect, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import CompareBinaryPane from './CompareBinaryPane.svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  compareGetBytes: vi.fn((_session: string, side: string, offset: number, count: number) =>
    Promise.resolve(
      Array.from({ length: count }, (_, i) => (side === 'right' && offset + i === 20 ? 0xee : (offset + i) % 200)),
    ),
  ),
}))

describe('CompareBinaryPane a11y', () => {
  it('has no violations with marked differences', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(CompareBinaryPane, {
      target,
      props: {
        result: {
          sessionId: 'a11y',
          kind: 'bytes',
          left: { fileName: 'left_sample.bin', totalBytes: 2_000, encoding: null },
          right: { fileName: 'right_sample.bin', totalBytes: 4_000, encoding: null },
          layout: null,
          bytes: { leftSize: 2_000, rightSize: 4_000, firstDifference: 20 },
        },
      },
    })
    await vi.waitFor(async () => {
      await tick()
      expect(target.querySelectorAll('.raw-row').length).toBeGreaterThan(0)
    })
    await expectNoA11yViolations(target)
  }, 20_000)
})
