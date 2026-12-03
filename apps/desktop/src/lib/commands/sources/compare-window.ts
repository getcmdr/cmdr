/**
 * The compare window's change-navigation keys (`Compare window`). Pure data; the window's
 * keydown asks `eventMatchesCommand` for each (`routes/compare/compare-keyboard.ts`). They're
 * chords, not bare letters, but they stay remappable like the viewer's keys: the compare window
 * reads rebindings through the same restricted-window snapshot. They ride no dispatch spine, so
 * `command-handlers/types.ts` exempts exactly this list.
 */
import type { CommandSource } from '../types'
import { sameOnAll } from '../platform-shortcuts'
import type { CommandId } from '../command-ids'
import { BLOCKED_BY_DIALOGS } from '../while-dialog-open'

/** Every compare key command: the window answers them itself, never the main window's spine. */
export const COMPARE_KEY_COMMAND_IDS = [
  'compare.nextChange',
  'compare.prevChange',
] as const satisfies readonly CommandId[]

/** Every entry shares these: the compare window answers them itself. */
const compareKey = {
  scope: 'Compare window',
  showInPalette: false,
  whileDialogOpen: BLOCKED_BY_DIALOGS,
} as const

export const compareWindowCommands: CommandSource[] = [
  // ⌥↓ / ⌥↑ step between changes: the house "move to the next item" chord
  // (`queue-window.ts`), and plain arrows stay the scroller's own.
  { id: 'compare.nextChange', nameKey: 'commands.compareNextChange.label', shortcuts: sameOnAll('⌥↓'), ...compareKey },
  { id: 'compare.prevChange', nameKey: 'commands.comparePrevChange.label', shortcuts: sameOnAll('⌥↑'), ...compareKey },
]
