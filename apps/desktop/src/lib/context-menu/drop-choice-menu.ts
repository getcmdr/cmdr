/**
 * The menu a right-button drop opens where the platform asks (`convention('rightDrag')` is
 * `asksOnDrop`, Windows): Copy here, Move here, and Cancel, as File Explorer's right-drag menu has
 * them. Drawn by the window's in-page menu (`window-context-menu.ts`'s `askDropChoice`).
 *
 * Decision/Why: these rows live here, not in `cmdr-menu`, like the text-field menu's. They aren't
 * Cmdr commands: a pick answers the one drop waiting on it (`drag-drop-controller.svelte.ts`), so it
 * never reaches the backend. Explorer's "Create shortcuts here" is left out: Cmdr makes no links.
 */

import type { Row } from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'

/** What a right-button drop does, once the person picked. */
export type DropChoice = 'copy' | 'move'

/** Each row's id. Page-local: these rows never reach the backend. */
const ROW_IDS = {
  copy: 'drop_choice_copy',
  move: 'drop_choice_move',
  cancel: 'drop_choice_cancel',
} as const

const LABELS: Record<keyof typeof ROW_IDS, MessageKey> = {
  copy: 'fileExplorer.drop.choice.copyHere',
  move: 'fileExplorer.drop.choice.moveHere',
  cancel: 'fileExplorer.drop.choice.cancel',
}

/** The menu's name for a screen reader: it has no header line. */
export const DROP_CHOICE_MENU_LABEL: MessageKey = 'fileExplorer.drop.choice.label'

function item(choice: keyof typeof ROW_IDS): Row {
  return {
    kind: 'item',
    id: ROW_IDS[choice],
    label: { key: LABELS[choice], args: {} },
    shortcut: null,
    ariaKeyshortcuts: null,
    enabled: true,
  }
}

/**
 * The rows, in Explorer's order. `suggested` (what a left-button drop would have done) goes first,
 * where Explorer puts its bold default.
 */
export function dropChoiceRows(suggested: DropChoice): Row[] {
  const choices: DropChoice[] = suggested === 'move' ? ['move', 'copy'] : ['copy', 'move']
  return [...choices.map(item), { kind: 'separator' }, item('cancel')]
}

/** The choice a row id names; `null` for Cancel or an id that isn't one of this menu's. */
export function dropChoiceOf(menuId: string): DropChoice | null {
  if (menuId === ROW_IDS.copy) return 'copy'
  if (menuId === ROW_IDS.move) return 'move'
  return null
}
