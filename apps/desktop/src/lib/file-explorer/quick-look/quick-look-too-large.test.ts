import { describe, it, expect, vi, beforeEach } from 'vitest'

const { addToastMock } = vi.hoisted(() => ({ addToastMock: vi.fn() }))

vi.mock('#lib/ui/toast/index.js', () => ({ addToast: addToastMock }))

// Only the reference `addToast` receives matters here, not the template.
vi.mock('./QuickLookTooLargeToastContent.svelte', () => ({
  default: { __toastContent: 'QuickLookTooLargeToastContent' },
}))

import { showQuickLookTooLarge, QUICK_LOOK_TOO_LARGE_TOAST_ID } from './quick-look-too-large'
import QuickLookTooLargeToastContent from './QuickLookTooLargeToastContent.svelte'

const ENTRY = '/x/videos.zip/huge.mov'

describe('showQuickLookTooLarge', () => {
  beforeEach(() => {
    addToastMock.mockReset()
  })

  it('suggests unpacking a file inside an archive, and copying any other file over', () => {
    showQuickLookTooLarge(67_000_000, 50_000_000, ENTRY)
    showQuickLookTooLarge(67_000_000, 50_000_000, 'mtp://1:1/1/DCIM/huge.mov')

    const inside = addToastMock.mock.calls.map(
      ([, options]) => (options as { props: { insideArchive: boolean } }).props.insideArchive,
    )
    expect(inside).toEqual([true, false])
  })

  it('shows one transient toast that hides by itself after the time a next step gets', () => {
    showQuickLookTooLarge(67_000_000, 50_000_000, ENTRY)

    expect(addToastMock).toHaveBeenCalledTimes(1)
    const [content, options] = addToastMock.mock.calls[0] as [unknown, Record<string, unknown>]
    expect(content).toBe(QuickLookTooLargeToastContent)
    expect(options).toMatchObject({
      id: QUICK_LOOK_TOO_LARGE_TOAST_ID,
      level: 'info',
      dismissal: 'transient',
      timeoutMs: 15_000,
    })
  })

  it('reads the limit in decimal units, as its "(MB)" setting is set', () => {
    showQuickLookTooLarge(67_000_000, 50_000_000, ENTRY)

    const [, options] = addToastMock.mock.calls[0] as [unknown, { props: { sizeText: string; limitText: string } }]
    expect(options.props.limitText).toBe('50 MB')
    expect(options.props.sizeText).not.toBe('')
  })

  it('re-adds under the same id, so cursoring replaces the toast instead of stacking them', () => {
    showQuickLookTooLarge(67_000_000, 50_000_000, ENTRY)
    showQuickLookTooLarge(90_000_000, 50_000_000, ENTRY)

    const ids = addToastMock.mock.calls.map(([, options]) => (options as { id: string }).id)
    expect(ids).toEqual([QUICK_LOOK_TOO_LARGE_TOAST_ID, QUICK_LOOK_TOO_LARGE_TOAST_ID])
  })
})
