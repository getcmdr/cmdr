/**
 * A chat continued from the "Tell me about this" card: the card stays on screen from the handoff to the stored row, the
 * first message carries it exactly once, and no refusal costs the person the card or their words.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import type {
  AskCmdrErrorKind,
  AskCmdrSendOutcome,
  AskCmdrStreamEvent,
  ConversationDetailView,
  MessageView,
} from '#lib/tauri-commands/index.js'
import type { AboutCardView, CancelOutcomeView } from '#lib/ipc/bindings.js'

type Send = (c: number | null, t: string, a: unknown[], d: string[], h: string | null) => Promise<AskCmdrSendOutcome>
const sendMock = vi.fn<Send>()
const cancelMock = vi.fn<(id: number) => Promise<CancelOutcomeView>>()
const getMock = vi.fn<(id: number) => Promise<ConversationDetailView | null>>()
const listMock = vi.fn(() => Promise.resolve([{ id: 77 }]))

vi.mock('#lib/tauri-commands/index.js', () => ({
  sendAskCmdrMessage: (...args: Parameters<Send>) => sendMock(...args),
  cancelAskCmdr: (id: number) => cancelMock(id),
  listAskCmdrConversations: () => listMock(),
  getAskCmdrConversation: (id: number) => getMock(id),
  recordAskCmdrSlotChange: vi.fn(() => Promise.resolve([])),
}))
vi.mock('#lib/app-status-store.js', () => ({ saveAppStatus: vi.fn() }))
vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ warn: vi.fn(), info: vi.fn(), debug: vi.fn(), error: vi.fn() }),
}))
vi.mock('#lib/file-explorer/pane/explorer-state.svelte.js', () => ({ explorerState: { setRailFocused: vi.fn() } }))
vi.mock('./rail-window', () => ({
  growMainWindowForRail: vi.fn(() => Promise.resolve()),
  shrinkMainWindowForRail: vi.fn(() => Promise.resolve()),
}))
vi.mock('./ask-cmdr-gate.svelte', () => ({ refreshRailGate: vi.fn(() => Promise.resolve('chat')) }))

import {
  askCmdrState,
  continueWithoutCard,
  ensureThreadLoaded,
  newChat,
  openNewChat,
  openNewChatFromCard,
  openNewChatWith,
  sendMessage,
  stopStreaming,
  switchToThread,
} from './ask-cmdr-trigger.svelte'
import { buildRailMessages } from './ask-cmdr-history'
import { handleTurnEvent, resetTurnBookkeeping } from './ask-cmdr-stream.svelte'
import { handedCard } from './ask-cmdr-about-card-fixture'

const THREAD = 4
const card = handedCard()
const handOff = { handoffId: 'handoff-1', card }

const accepted: AskCmdrSendOutcome = { accepted: true, conversationId: THREAD, run: 1 }
const refused = (kind: AskCmdrErrorKind): AskCmdrSendOutcome => ({ accepted: false, kind, detail: null, managed: null })

async function flush(): Promise<void> {
  for (let i = 0; i < 6; i++) await Promise.resolve()
}

function fire(event: AskCmdrStreamEvent, run: number | null = null): void {
  handleTurnEvent({ conversationId: THREAD, run, event })
}

function openerRow(id: number, text: string): MessageView {
  return {
    id,
    seq: 1,
    role: 'user',
    blocks: [
      { type: 'aboutCard', card },
      { type: 'text', text },
    ],
    createdAt: 0,
    turnId: id,
    duringTurn: false,
    turnStats: null,
  } as MessageView
}

function detail(messages: MessageView[], unsentCard: AboutCardView | null = null): ConversationDetailView {
  return {
    conversation: { id: THREAD, title: 't', createdAt: 0, updatedAt: 0, archived: false, origin: null },
    totalMessages: messages.length,
    messages,
    turnInFlightSinceSeq: null,
    turnInFlightRun: null,
    spendQuestion: null,
    lastContextUsage: null,
    unsentCard,
  } as unknown as ConversationDetailView
}

const kinds = (): string[] => askCmdrState.messages.map((item) => item.kind)
const handoffsSent = (): (string | null)[] => sendMock.mock.calls.map((call) => call[4])

beforeEach(() => {
  newChat()
  resetTurnBookkeeping()
  askCmdrState.open = false
  askCmdrState.returnedText = null
  sendMock.mockReset().mockResolvedValue(accepted)
  cancelMock.mockReset().mockResolvedValue({ tripped: 1, live: 1 })
  getMock.mockReset().mockResolvedValue(null)
  listMock.mockClear()
})

describe('opening a chat on a card', () => {
  it('shows the card in a fresh chat with nothing sent, staged, or typed, and never loads a thread over it', async () => {
    askCmdrState.conversationId = 9
    askCmdrState.attachments = [{ path: '/old', kind: 'file' }]
    const focusBefore = askCmdrState.composerFocusRequest
    openNewChatFromCard(handOff)
    await flush()
    await ensureThreadLoaded()
    expect(askCmdrState.open).toBe(true)
    expect(askCmdrState.conversationId).toBeNull()
    expect(askCmdrState.messages).toEqual([{ kind: 'aboutCard', id: null, card }])
    expect(askCmdrState.attachments).toEqual([])
    expect(askCmdrState.returnedText).toBeNull()
    expect(askCmdrState.composerFocusRequest).toBe(focusBefore + 1)
    expect(sendMock).not.toHaveBeenCalled()
    expect(listMock).not.toHaveBeenCalled()
  })

  it('drops an unsent card on New chat and on opening another thread', async () => {
    openNewChatFromCard(handOff)
    openNewChat()
    sendMessage('something else')
    expect(kinds()).toEqual(['user'])

    newChat()
    openNewChatFromCard(handOff)
    getMock.mockResolvedValue(detail([]))
    await switchToThread(THREAD)
    expect(kinds()).toEqual([])
    sendMessage('in the other thread')
    expect(handoffsSent()).toEqual([null, null])
  })
})

describe('the first message', () => {
  it('carries the card once: the next one goes into the thread with no id', async () => {
    openNewChatFromCard(handOff)
    sendMessage('Can I delete it?')
    await flush()
    fire({ type: 'userPersisted', messageId: 10, seq: 1, opener: openerRow(10, 'Can I delete it?') })
    fire({ type: 'stopped', turn: null })
    sendMessage('And why?')
    expect(sendMock.mock.calls.map(([thread, , , , id]) => [thread, id])).toEqual([
      [null, 'handoff-1'],
      [THREAD, null],
    ])
  })

  it('reads the same live as after a reload', async () => {
    openNewChatFromCard(handOff)
    sendMessage('Can I delete it?')
    await flush()
    const opener = openerRow(10, 'Can I delete it?')
    fire({ type: 'userPersisted', messageId: 10, seq: 1, opener })
    expect(askCmdrState.messages).toEqual(buildRailMessages(detail([opener])))
    expect(kinds()).toEqual(['aboutCard', 'user'])
  })

  it.each(['askCmdrOff', 'localWindowTooSmall', 'provider'] as const)(
    'keeps the card, its id, and the text when the backend refuses with %s',
    async (kind) => {
      openNewChatFromCard(handOff)
      sendMock.mockResolvedValueOnce(refused(kind))
      sendMessage('Can I delete it?')
      await flush()
      expect(kinds()).toEqual(['aboutCard', 'user', 'error'])
      expect(askCmdrState.messages[1]).toMatchObject({ text: 'Can I delete it?' })
      sendMessage('Again')
      expect(handoffsSent()).toEqual(['handoff-1', 'handoff-1'])
    },
  )

  it('keeps the card when the invoke itself breaks', async () => {
    openNewChatFromCard(handOff)
    sendMock.mockRejectedValueOnce(new Error('no such command'))
    sendMessage('Can I delete it?')
    await flush()
    sendMessage('Again')
    expect(kinds()[0]).toBe('aboutCard')
    expect(handoffsSent()).toEqual(['handoff-1', 'handoff-1'])
  })

  it('a Stop before the answer holds the next send, so it lands in the thread that has the card', async () => {
    let answer: (outcome: AskCmdrSendOutcome) => void = () => {}
    sendMock.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)))
    openNewChatFromCard(handOff)
    sendMessage('first')
    stopStreaming()
    sendMessage('second, too early')
    expect(sendMock).toHaveBeenCalledTimes(1)
    answer(accepted)
    await flush()
    sendMessage('second')
    expect(sendMock).toHaveBeenLastCalledWith(THREAD, 'second', [], [], null)
  })
})

describe('a first turn that stored nothing', () => {
  async function failedFirstTurn(): Promise<void> {
    openNewChatFromCard(handOff)
    sendMessage('first')
    await flush()
    fire({ type: 'failed', kind: 'rateLimited', detail: null, managed: null, turn: null })
  }

  it('keeps the card on screen, and the next message is the one that stores it', async () => {
    await failedFirstTurn()
    expect(kinds()).toEqual(['aboutCard', 'user', 'error'])
    sendMessage('second')
    fire({ type: 'userPersisted', messageId: 12, seq: 1, opener: openerRow(12, 'second') })
    expect(handoffsSent()).toEqual(['handoff-1', null])
    expect(askCmdrState.messages.filter((item) => item.kind === 'aboutCard')).toEqual([
      { kind: 'aboutCard', id: 12, card },
    ])
  })

  it('shows the card the backend still holds when the thread is opened again, as after a reload', async () => {
    // Nothing in this window ever saw the card: the thread's detail is the only source.
    getMock.mockResolvedValue(detail([], card))
    await switchToThread(THREAD)
    expect(askCmdrState.messages).toEqual([{ kind: 'aboutCard', id: null, card }])
    sendMessage('second')
    fire({ type: 'userPersisted', messageId: 12, seq: 1, opener: openerRow(12, 'second') })
    expect(askCmdrState.messages.map((item) => [item.kind, 'id' in item ? item.id : null])).toEqual([
      ['aboutCard', 12],
      ['user', 12],
    ])
    expect(handoffsSent()).toEqual([null])
  })
})

describe('coming back to a thread around the moment its card is stored', () => {
  const opener = openerRow(10, 'first')
  const persisted: AskCmdrStreamEvent = { type: 'userPersisted', messageId: 10, seq: 1, opener }
  const both = [
    { kind: 'aboutCard', id: 10, card },
    { kind: 'user', id: 10, text: 'first', attachments: [] },
  ]

  /** Reopens the thread, its detail answered by the returned function. */
  function reopen(): (answer: ConversationDetailView) => Promise<void> {
    let answer: (value: ConversationDetailView) => void = () => {}
    getMock.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)))
    const switched = switchToThread(THREAD)
    return async (value) => {
      answer(value)
      await switched
    }
  }

  const running = (value: ConversationDetailView): ConversationDetailView => ({ ...value, turnInFlightRun: 1 })

  it('left before the send was answered, it still opens on the card', async () => {
    let accept: (outcome: AskCmdrSendOutcome) => void = () => {}
    sendMock.mockReturnValueOnce(new Promise((resolve) => (accept = resolve)))
    openNewChatFromCard(handOff)
    sendMessage('first')
    openNewChat()
    accept(accepted)
    await flush()
    expect(kinds()).toEqual([])
    await reopen()(detail([], card))
    expect(askCmdrState.messages).toEqual([{ kind: 'aboutCard', id: null, card }])
  })

  it('stored just before the load: the row draws it, once, whatever is heard after', async () => {
    await reopen()(running(detail([opener])))
    expect(askCmdrState.messages).toEqual(both)
    fire(persisted)
    expect(askCmdrState.messages).toEqual(both)
  })

  it('stored just after the load: the held card becomes the row’s', async () => {
    await reopen()(running(detail([], card)))
    fire(persisted)
    expect(askCmdrState.messages).toEqual(both)
  })

  it('stored while the load is on its way back, and read before it: neither the card nor the question is lost', async () => {
    const land = reopen()
    fire(persisted)
    await land(running(detail([], card)))
    expect(askCmdrState.messages).toEqual(both)
  })

  it('stored while the load is on its way back, and read after it: nothing doubles', async () => {
    const land = reopen()
    fire(persisted)
    await land(running(detail([opener])))
    expect(askCmdrState.messages).toEqual(both)
  })
})

describe('a thread switch that fails to load while the first send is out', () => {
  it('leaves the chat, its card, and its send together: the next message goes into the thread that holds the card', async () => {
    let accept: (outcome: AskCmdrSendOutcome) => void = () => {}
    sendMock.mockReturnValueOnce(new Promise((resolve) => (accept = resolve)))
    openNewChatFromCard(handOff)
    sendMessage('first')
    getMock.mockResolvedValueOnce(null)
    await switchToThread(8)
    sendMessage('too early')
    expect(sendMock).toHaveBeenCalledTimes(1)
    accept(accepted)
    await flush()
    expect(kinds()).toEqual(['aboutCard', 'user'])
    expect(askCmdrState.aboutHandoffId).toBeNull()
    sendMessage('second')
    expect(sendMock).toHaveBeenLastCalledWith(THREAD, 'second', [], [], null)
  })
})

describe('a card Cmdr no longer has', () => {
  const chip = { path: '/Users/test_user_1/b.txt', kind: 'file' as const }

  async function goneCard(): Promise<void> {
    openNewChatFromCard(handOff)
    askCmdrState.attachments = [chip]
    sendMock.mockResolvedValueOnce(refused('aboutCardGone'))
    sendMessage('Can I delete it?')
    await flush()
  }

  it('hands the text and the chips back to the composer and says so once, however often it is tried', async () => {
    await goneCard()
    expect(kinds()).toEqual(['aboutCard', 'error'])
    expect(askCmdrState.returnedText).toBe('Can I delete it?')
    expect(askCmdrState.attachments).toEqual([chip])
    sendMock.mockResolvedValueOnce(refused('aboutCardGone'))
    sendMessage('Can I delete it?')
    await flush()
    expect(kinds()).toEqual(['aboutCard', 'error'])
    // ❌ Never a silent send without the card.
    expect(handoffsSent()).toEqual(['handoff-1', 'handoff-1'])
  })

  it('says so even when the person stopped the send first', async () => {
    openNewChatFromCard(handOff)
    sendMock.mockResolvedValueOnce(refused('aboutCardGone'))
    sendMessage('Can I delete it?')
    stopStreaming()
    await flush()
    expect(kinds()).toEqual(['aboutCard', 'error'])
    expect(askCmdrState.returnedText).toBe('Can I delete it?')
  })

  it('goes on without the card on the person’s word, the item attached instead', async () => {
    await goneCard()
    continueWithoutCard()
    expect(kinds()).toEqual([])
    expect(askCmdrState.attachments).toEqual([chip, { path: card.item.path, kind: 'file' }])
    sendMessage('Can I delete it?')
    expect(handoffsSent()).toEqual(['handoff-1', null])
  })
})

describe('a card with nothing to hand over', () => {
  it('opens a fresh chat with the item staged and the prompt box empty', () => {
    openNewChatWith([{ path: '/Users/test_user_1/a.dmg', kind: 'file' }])
    expect(askCmdrState.messages).toEqual([])
    expect(askCmdrState.attachments).toEqual([{ path: '/Users/test_user_1/a.dmg', kind: 'file' }])
    expect(askCmdrState.returnedText).toBeNull()
  })
})
