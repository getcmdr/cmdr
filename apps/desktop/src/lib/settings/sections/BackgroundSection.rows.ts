/**
 * The searchable non-setting row of `BackgroundSection.svelte`: "Open Cmdr at login", an
 * OS-backed row with no store key (the login item lives in the OS).
 *
 * Declaration only: it makes the row findable and never decides what renders. The section
 * gates the row on `shouldShow(id)` with this id.
 */

import type { SearchableRow } from '../types'

export const backgroundRows: SearchableRow[] = [
  {
    id: 'row:behavior.openAtLogin',
    section: ['Behavior', 'Background'],
    labelKey: 'settings.behavior.openAtLogin.label',
    keywordsKey: 'settings.behavior.openAtLogin.keywords',
  },
]
