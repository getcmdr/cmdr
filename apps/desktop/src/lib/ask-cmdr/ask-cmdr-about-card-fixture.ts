/**
 * A handed-over "Tell me about this" card for the rail's tests, built from the gallery's cards, so its rows are the ones
 * the shipping card draws.
 */

import type { AboutCardView, AboutFact } from '#lib/ipc/bindings.js'
import { aboutThisFixtures } from '#lib/dialog-gallery/fixtures/about-this.js'

/** The gallery's card `id` as the backend hands it over. */
export function handedCard(id = 'verdict-done', overrides: Partial<AboutCardView> = {}): AboutCardView {
  const card = aboutThisFixtures[id]
  if (!card?.plan || !card.derived) throw new Error(`no fixture card ${id} with a plan`)
  const { verdict, subject } = card
  return {
    gatheredAt: 1_790_000_000,
    item: { volumeId: 'root', path: subject.path, name: subject.name, isFolder: subject.isDirectory },
    take:
      verdict?.status === 'planned' && verdict.text !== ''
        ? {
            text: verdict.text,
            finished: verdict.ending?.kind === 'done',
            trust: verdict.trust,
            contents: verdict.given,
          }
        : null,
    plan: card.plan,
    facts: Object.values<AboutFact>(card.facts),
    removal: card.derived.removal,
    ...overrides,
  }
}
