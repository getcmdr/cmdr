/**
 * Which row of the thread is which, over the real rail and store: what a person opened in one thread stays there, and a
 * row on screen keeps its place in the DOM (focus, selection, its live region) while a running turn's ids land on it.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import type {
  AskCmdrSendOutcome,
  AskCmdrStreamEvent,
  ConversationDetailView,
  MessageView,
} from '#lib/tauri-commands/index.js'

const getMock = vi.fn<(id: number) => Promise<ConversationDetailView | null>>()

vi.mock('#lib/tauri-commands/index.js', () => ({
  sendAskCmdrMessage: (): Promise<AskCmdrSendOutcome> => Promise.resolve({ accepted: true, conversationId: 4, run: 1 }),
  cancelAskCmdr: vi.fn(() => Promise.resolve({ tripped: 1, live: 1 })),
  listAskCmdrConversations: vi.fn(() => Promise.resolve([])),
  getAskCmdrConversation: (id: number) => getMock(id),
  recordAskCmdrSlotChange: vi.fn(() => Promise.resolve([])),
}))
vi.mock('#lib/app-status-store.js', () => ({ saveAppStatus: vi.fn() }))
vi.mock('#lib/file-explorer/pane/explorer-state.svelte.js', () => ({
  explorerState: { setRailFocused: vi.fn(), getRailFocused: () => true },
}))
vi.mock('./rail-window', () => ({
  growMainWindowForRail: vi.fn(() => Promise.resolve()),
  shrinkMainWindowForRail: vi.fn(() => Promise.resolve()),
}))
vi.mock('./ask-cmdr-gate.svelte', () => ({ refreshRailGate: () => Promise.resolve('chat'), railGate: () => 'chat' }))
vi.mock('./ask-cmdr-slot-status.svelte', () => ({
  providerGap: () => null,
  slotStatusState: { status: null },
  refreshSlotStatus: vi.fn(() => Promise.resolve()),
  watchSlotStatus: () => () => {},
}))
vi.mock('./ask-cmdr-drop', () => ({ installComposerDrop: () => Promise.resolve(() => {}) }))
vi.mock('./AskCmdrCostFooter.svelte', async () => ({
  default: (await import('../../../test/fixtures/content-marker-fixture.svelte')).default,
}))

import AskCmdrRail from './AskCmdrRail.svelte'
import { newChat, sendMessage, switchToThread } from './ask-cmdr-trigger.svelte'
import { handleTurnEvent, resetTurnBookkeeping } from './ask-cmdr-stream.svelte'

let mounted: ReturnType<typeof mount> | null = null
let target: HTMLElement

function row(id: number, blocks: MessageView['blocks']): MessageView {
  return {
    id,
    seq: 1,
    role: 'user',
    blocks,
    createdAt: 0,
    turnId: id,
    duringTurn: false,
    turnStats: null,
  } as MessageView
}

/** A thread a wake opened: one digest, folded until somebody opens it. */
function wakeThread(id: number): ConversationDetailView {
  const digest = {
    type: 'wakeDigest',
    folders: [{ folder: `/Users/test_user_1/${String(id)}`, created: 1, modified: 0, removed: 0, renamed: 0 }],
    rollups: [],
  } as MessageView['blocks'][number]
  return {
    conversation: { id, title: 't', createdAt: 0, updatedAt: 0, archived: false, origin: null },
    totalMessages: 1,
    messages: [row(id * 10, [digest])],
    turnInFlightSinceSeq: null,
    turnInFlightRun: null,
    spendQuestion: null,
    lastContextUsage: null,
  } as unknown as ConversationDetailView
}

function fire(event: AskCmdrStreamEvent): void {
  handleTurnEvent({ conversationId: 4, run: 1, event })
  flushSync()
}

async function settle(): Promise<void> {
  for (let i = 0; i < 6; i++) await tick()
  flushSync()
}

function one(selector: string): HTMLElement {
  const found = target.querySelector<HTMLElement>(selector)
  if (!found) throw new Error(`no ${selector}`)
  return found
}

beforeEach(() => {
  newChat()
  resetTurnBookkeeping()
  target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(AskCmdrRail, {
    target,
    props: {
      readSelection: () => Promise.resolve({ kind: 'refs' as const, refs: [], leftOut: 0 }),
      revealPath: () => Promise.resolve(),
    },
  })
  flushSync()
})

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  target.remove()
})

describe('the thread’s rows', () => {
  it('what was opened in one thread isn’t open in the next', async () => {
    getMock.mockImplementation((id) => Promise.resolve(wakeThread(id)))
    await switchToThread(1)
    flushSync()
    one('.digest-toggle').click()
    flushSync()
    expect(one('.digest-toggle').getAttribute('aria-expanded')).toBe('true')

    await switchToThread(2)
    flushSync()
    expect(one('.digest-toggle').getAttribute('aria-expanded')).toBe('false')
  })

  it('a running turn’s rows keep their elements as ids land, a line goes in above them, and the turn ends', async () => {
    sendMessage('what is here?')
    await settle()
    fire({ type: 'assistantStarted' })
    fire({ type: 'textDelta', text: 'Looking.' })
    const typed = one('.bubble')
    const prose = one('.prose')

    fire({ type: 'modelChanged', messageId: 9, seq: 0, model: 'model-b' })
    fire({
      type: 'userPersisted',
      messageId: 10,
      seq: 1,
      opener: row(10, [{ type: 'text', text: 'what is here?' }]),
    })
    fire({ type: 'toolCallStarted', callId: 'c1', tool: 'app_state' })
    fire({
      type: 'toolCallsResolved',
      messageId: 11,
      calls: [{ callId: 'c1', tool: 'app_state', subject: { kind: 'panes' }, repeatOf: null }],
    })
    fire({
      type: 'done',
      messageId: 12,
      seq: 3,
      stop: 'completed',
      usage: { promptTokens: 1, completionTokens: 2 },
      turn: null,
    })

    expect(target.querySelector('.model-change')).not.toBeNull()
    expect(one('.bubble')).toBe(typed)
    expect(one('.prose')).toBe(prose)
  })
})
