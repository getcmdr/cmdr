/**
 * The raw Markdown a thread message's copy button puts on the clipboard (#1928): a prompt as the
 * person typed it, and a reply as its rounds' model text, in order, one blank line apart. Never
 * rendered HTML and never tool lines, so the text pastes cleanly into an issue, a note, or
 * another agent. A "Tell me about this" card's copy is its AI take, the one part somebody wrote. It crosses no XSS boundary: it's copied as text and ❌ never rendered.
 */
import type { RailMessage } from './ask-cmdr-messages'

/** The message's Markdown, or `null` when there's nothing to copy (no prose yet, a reply still
 * streaming, or an item nobody wrote, like a model-change line). */
export function messageMarkdown(message: RailMessage): string | null {
  if (message.kind === 'user') return message.text === '' ? null : message.text
  if (message.kind === 'aboutCard') return message.card.take?.text ?? null
  if (message.kind !== 'assistant' || message.streaming) return null
  const parts = message.rounds.map((round) => round.text.trim()).filter((text) => text !== '')
  return parts.length === 0 ? null : parts.join('\n\n')
}
