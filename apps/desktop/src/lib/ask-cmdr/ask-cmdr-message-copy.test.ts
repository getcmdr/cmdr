/**
 * What a message's copy button puts on the clipboard: the raw Markdown, never rendered HTML or
 * tool lines (#1928).
 */
import { describe, it, expect } from 'vitest'
import { messageMarkdown } from './ask-cmdr-message-copy'
import type { AssistantItem, RailMessage, Round } from './ask-cmdr-messages'

function assistant(rounds: Round[], streaming = false): AssistantItem {
  return { kind: 'assistant', id: 1, turnId: 1, rounds, thinking: false, stalled: false, streaming, stats: null }
}

function round(text: string, calls: Round['calls'] = []): Round {
  return { messageId: 1, text, calls }
}

describe('messageMarkdown', () => {
  it('copies a prompt exactly as typed', () => {
    const message: RailMessage = {
      kind: 'user',
      id: 1,
      text: '  Find **big** files\n- in ~/Downloads  ',
      attachments: [],
    }
    expect(messageMarkdown(message)).toBe('  Find **big** files\n- in ~/Downloads  ')
  })

  it("joins a reply's rounds in order, one blank line apart, as raw Markdown", () => {
    const message = assistant([round('First, **a look**.\n'), round(''), round('Then `the answer`:\n\n- one')])
    expect(messageMarkdown(message)).toBe('First, **a look**.\n\nThen `the answer`:\n\n- one')
  })

  it('leaves tool lines out', () => {
    const call = { callId: 'c1' } as unknown as Round['calls'][number]
    expect(messageMarkdown(assistant([round('Looking.', [call]), round('Done.')]))).toBe('Looking.\n\nDone.')
  })

  it('offers nothing for a reply with no prose, or one still streaming', () => {
    expect(messageMarkdown(assistant([round('  ')]))).toBeNull()
    expect(messageMarkdown(assistant([round('Half an ans')], true))).toBeNull()
  })

  it('offers nothing for an empty prompt or a non-message item', () => {
    expect(messageMarkdown({ kind: 'user', id: 1, text: '', attachments: [] })).toBeNull()
    expect(messageMarkdown({ kind: 'modelChange', model: 'x' } as unknown as RailMessage)).toBeNull()
  })
})
