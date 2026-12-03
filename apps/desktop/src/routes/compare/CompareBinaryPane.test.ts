import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import CompareBinaryPane from './CompareBinaryPane.svelte'
import { compareGetBytes, type CompareOpenResult } from '#lib/tauri-commands/index.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  compareGetBytes: vi.fn(),
}))

const LEFT_NAME = 'left_sample.bin'
const RIGHT_NAME = 'right_sample.bin'

function openResult(overrides: {
  leftSize: number
  rightSize: number
  firstDifference: number | null
}): CompareOpenResult {
  return {
    sessionId: 'compare-test',
    kind: 'bytes',
    left: { fileName: LEFT_NAME, totalBytes: overrides.leftSize, encoding: null },
    right: { fileName: RIGHT_NAME, totalBytes: overrides.rightSize, encoding: null },
    layout: null,
    bytes: overrides,
  }
}

/** Both files count up from zero; the right one has 0xEE at `differsAt`. */
function serveBytes(differsAt: number | null): void {
  vi.mocked(compareGetBytes).mockImplementation((_session, side, offset, count) =>
    Promise.resolve(
      Array.from({ length: count }, (_, i) => {
        const at = offset + i
        return side === 'right' && at === differsAt ? 0xee : at % 200
      }),
    ),
  )
}

let target: HTMLDivElement
let instance: ReturnType<typeof mount> | null = null

async function render(result: CompareOpenResult): Promise<void> {
  target = document.createElement('div')
  document.body.appendChild(target)
  instance = mount(CompareBinaryPane, { target, props: { result } })
  await vi.waitFor(async () => {
    await tick()
    expect(target.querySelectorAll('.raw-row').length).toBeGreaterThan(0)
  })
}

beforeEach(() => {
  vi.mocked(compareGetBytes).mockReset()
})

afterEach(async () => {
  if (instance) await unmount(instance)
  instance = null
  target.remove()
})

describe('CompareBinaryPane', () => {
  it('says the files are identical, with nothing marked', async () => {
    serveBytes(null)
    await render(openResult({ leftSize: 64, rightSize: 64, firstDifference: null }))

    expect(target.querySelector('.verdict')?.textContent.trim()).toBe('The files are identical')
    expect(target.querySelector('.raw-cell.differs')).toBeNull()
    expect(target.textContent).not.toContain('First difference')
  })

  it('names both sizes when they differ and the first difference when there is one', async () => {
    serveBytes(20)
    await render(openResult({ leftSize: 2_000, rightSize: 4_000, firstDifference: 20 }))

    const verdict = target.querySelector('.verdict')?.textContent.replace(/\s+/g, ' ').trim()
    expect(verdict).toMatch(/^Sizes differ: .+ and .+ First difference at byte 20$/)
  })

  it('reports only the sizes when one file is a prefix of the other', async () => {
    serveBytes(null)
    await render(openResult({ leftSize: 100, rightSize: 200, firstDifference: null }))

    const verdict = target.querySelector('.verdict')?.textContent ?? ''
    expect(verdict).toContain('Sizes differ')
    expect(verdict).not.toContain('First difference')
  })

  it('uses thousands separators in the offset', async () => {
    serveBytes(1_234)
    await render(openResult({ leftSize: 5_000, rightSize: 5_000, firstDifference: 1_234 }))

    expect(target.querySelector('.verdict')?.textContent).toContain('First difference at byte 1,234')
  })

  it('opens both sides on the first difference and marks that byte, on the right side too', async () => {
    serveBytes(16 * 40 + 3)
    await render(openResult({ leftSize: 16 * 100, rightSize: 16 * 100, firstDifference: 16 * 40 + 3 }))

    // Each side reads from 16 rows above the top row, which is the difference's own row.
    const firstReads = vi.mocked(compareGetBytes).mock.calls.map(([, side, offset]) => [side, offset])
    expect(firstReads).toContainEqual(['left', 16 * 24])
    expect(firstReads).toContainEqual(['right', 16 * 24])

    await vi.waitFor(async () => {
      await tick()
      expect(target.querySelectorAll('.raw-hex .raw-cell.differs').length).toBe(2)
    })
    const marked = [...target.querySelectorAll('.raw-hex .raw-cell.differs')].map((c) => c.textContent)
    // One mark per side: the same offset (643 % 200 = 0x2B on the left), seen in each file.
    expect(marked).toEqual(['2B', 'EE'])
    expect(target.querySelectorAll('.raw-byte-view')).toHaveLength(2)
    expect(target.textContent).toContain(LEFT_NAME)
    expect(target.textContent).toContain(RIGHT_NAME)
  })

  it('jumps both sides back to the first difference with the button', async () => {
    serveBytes(16 * 5)
    await render(openResult({ leftSize: 16 * 100, rightSize: 16 * 100, firstDifference: 16 * 5 }))
    const views = [...target.querySelectorAll<HTMLElement>('.raw-byte-view')]
    expect(views).toHaveLength(2)

    // Scroll the left view away; the right one follows.
    views[0].scrollTop = 20 * 60
    views[0].dispatchEvent(new Event('scroll'))
    await tick()
    vi.mocked(compareGetBytes).mockClear()

    const button = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === 'First difference')
    if (!button) throw new Error('no jump button')
    button.click()
    await vi.waitFor(async () => {
      await tick()
      expect(vi.mocked(compareGetBytes).mock.calls.length).toBeGreaterThanOrEqual(2)
    })
    expect(vi.mocked(compareGetBytes).mock.calls.every(([, , offset]) => offset === 0)).toBe(true)
  })

  it('shows Hex and Binary as one shared mode for both sides', async () => {
    serveBytes(null)
    await render(openResult({ leftSize: 64, rightSize: 64, firstDifference: null }))
    expect(target.querySelectorAll('.raw-hex')).not.toHaveLength(0)

    const binary = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Binary')
    if (!binary) throw new Error('no binary toggle')
    binary.click()
    await vi.waitFor(async () => {
      await tick()
      expect(target.querySelectorAll('.raw-hex')).toHaveLength(0)
      expect(target.querySelectorAll('.raw-characters').length).toBeGreaterThan(0)
    })
  })
})
