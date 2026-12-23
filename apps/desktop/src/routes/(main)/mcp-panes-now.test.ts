import { beforeEach, describe, expect, it, vi } from 'vitest'
import { emit } from '@tauri-apps/api/event'
import { listenForPanesNow } from './mcp-panes-now'
import type { McpListenerContext } from './mcp-listeners'
import type { ExplorerAPI } from './explorer-api'

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(() => Promise.resolve()) }))

/** Asks over `explorer`, and answers once the reply went out. */
async function ask(explorer: Partial<ExplorerAPI> | undefined, payload: unknown = { requestId: 'req-1' }) {
  let handle: ((event: { payload: unknown }) => void) | undefined
  await listenForPanesNow({
    listenTauri: (_event: string, handler: (event: { payload: unknown }) => void) => {
      handle = handler
      return Promise.resolve()
    },
    getExplorer: () => explorer as ExplorerAPI | undefined,
  } as unknown as McpListenerContext)
  handle?.({ payload })
  await vi.waitFor(() => {
    expect(emit).toHaveBeenCalledOnce()
  })
}

describe('mcp-panes-now', () => {
  beforeEach(() => vi.mocked(emit).mockClear())

  it('pushes both panes and their tabs before it says where they are', async () => {
    const order: string[] = []
    const push = (what: string) => () => {
      order.push(what)
      return Promise.resolve(true)
    }
    await ask({
      // A folder that never holds still is pushed all the same, and its place is what's asked.
      syncPaneStateToMcp: vi.fn((pane: 'left' | 'right') => push(pane)().then(() => false)),
      syncTabsToMcp: vi.fn(() => push('tabs')().then(() => undefined)),
      getFocusedPane: () => {
        order.push('answered')
        return 'right' as const
      },
      getPaneLocation: (pane: 'left' | 'right') => ({ volumeId: 'root', volumePath: '/', path: `/${pane}` }),
    })
    expect(order).toEqual(['left', 'right', 'tabs', 'answered'])
    expect(emit).toHaveBeenCalledExactlyOnceWith('mcp-response', {
      requestId: 'req-1',
      ok: true,
      focused: 'right',
      left: '/left',
      right: '/right',
    })
  })

  it('answers no place when a push breaks, or with no explorer', async () => {
    await ask(undefined)
    expect(emit).toHaveBeenCalledExactlyOnceWith('mcp-response', expect.objectContaining({ ok: false }))
    vi.mocked(emit).mockClear()
    await ask({
      syncPaneStateToMcp: () => Promise.reject(new Error('gone')),
      syncTabsToMcp: () => Promise.resolve(),
    })
    expect(emit).toHaveBeenCalledExactlyOnceWith('mcp-response', { requestId: 'req-1', ok: false, error: 'gone' })
  })
})
