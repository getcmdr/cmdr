/**
 * The searchable non-setting row of `SendToCard.svelte`, the "Send to" card in
 * Behavior › Opening files.
 *
 * Declaration only: it makes the card findable and never decides what renders. The
 * card gates itself on `shouldShow(id)` with this id, and joins the index only where
 * the card renders.
 */

import type { SearchableRow } from '../types'

export const sendToRows: SearchableRow[] = [
  {
    id: 'row:behavior.sendTo',
    section: ['Behavior', 'Opening files'],
    labelKey: 'settings.sendTo.card.title',
    cardKey: 'settings.sendTo.card.title',
    keywordsKey: 'settings.behavior.sendTo.keywords',
    needsCapability: 'openWithRules',
  },
]
