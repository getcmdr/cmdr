/**
 * The copy, move, compress, and extract keys inside the open transfer dialog: the active operation's key
 * steps the destination box's selection (`destination-selection.ts`), another operation's switches
 * to it. Keys pressed before the box is ready (`pending-press-keys.ts`, then the mount's own
 * awaits) wait here and run in order. `DETAILS.md` § "The operation keys inside the dialog".
 */

import { flushSync } from 'svelte'
import type { DialogOperation } from '../write-operation-types'
import type { TextRange } from '#lib/file-explorer/rename/rename-selection.js'
import type { CommandId } from '#lib/commands/command-ids.js'
import { claimMenuCommand } from '#lib/commands/menu-claims.js'
import { createKeyRoadEcho } from '#lib/presets/preset-keys.js'
import { claimKey } from '#lib/shortcuts/claim-key.js'
import { comboMatchesCommand, resolveKeyCombo } from '#lib/shortcuts/index.js'
import { isTextCombo, menuKeyIsText } from '#lib/shortcuts/text-combos.js'
import { isTextInputTarget } from '#lib/utils/text-input-focus.js'
import { nameSelection, nextDestinationSelection, type LastNameIs } from './destination-selection'

/** The operations the dialog offers, each with the command whose key picks it. */
export const OPERATION_COMMANDS: Readonly<Record<DialogOperation, CommandId>> = {
  copy: 'file.copy',
  move: 'file.move',
  compress: 'file.compress',
  extract: 'file.extract',
}

const OPERATIONS: readonly DialogOperation[] = ['copy', 'move', 'compress', 'extract']

/** The operation this keypress asks for, or `null` when it's none, or a field's own key in a field. */
function operationOf(event: KeyboardEvent): DialogOperation | null {
  if (event.isComposing) return null
  const combo = resolveKeyCombo(event)
  const operation = OPERATIONS.find((candidate) => comboMatchesCommand(combo, OPERATION_COMMANDS[candidate]))
  if (operation === undefined || (isTextInputTarget(event.target) && isTextCombo(combo))) return null
  return operation
}

let measureContext: CanvasRenderingContext2D | null | undefined

/** Scrolls `range` into view, its start winning when it's wider than the box: `setSelectionRange` alone may not scroll. */
function revealRange(input: HTMLInputElement, range: TextRange): void {
  const style = getComputedStyle(input)
  const width = input.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0)
  if (width <= 0) return
  measureContext ??= document.createElement('canvas').getContext('2d')
  if (!measureContext) return
  measureContext.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`
  const left = measureContext.measureText(input.value.slice(0, range.start)).width
  const right = measureContext.measureText(input.value.slice(0, range.end)).width
  if (right > input.scrollLeft + width) input.scrollLeft = Math.ceil(right - width)
  if (left < input.scrollLeft) input.scrollLeft = Math.floor(left)
}

/** Selects `range` with its end moving under ⇧←, and brings a name into view. */
export function selectInBox(input: HTMLInputElement, range: TextRange): void {
  input.setSelectionRange(range.start, range.end, 'forward')
  if (range.start > 0) revealRange(input, range)
}

export interface OperationKeysDeps {
  /** Pressed while the opening press waited for its rows, in order. */
  queued: readonly DialogOperation[]
  /** Rename mode is a move and nothing else. */
  moveOnly: boolean
  /** The picked rows hold an archive. Without one there's no Extract cell, and its key does nothing. */
  offersExtract: boolean
  getActive: () => DialogOperation
  /** Whether a switch leaves the box's text (`readBoxAlike`). */
  keepsText: (change: { from: DialogOperation; to: DialogOperation }) => boolean
  /** The toggle's own handler. */
  changeOperation: (next: DialogOperation) => void
  getInput: () => HTMLInputElement | undefined
  getLastNameIs: () => LastNameIs
  /** True once a confirm is on its way: a later key mustn't change what it confirmed. */
  isLocked: () => boolean
}

export function createOperationKeys(deps: OperationKeysDeps) {
  /** What waits for the box's first focus and selection; `null` once that's done. */
  let waiting: DialogOperation[] | null = [...deps.queued]
  // One each: F5 then F6 inside the window are two presses, whichever roads they took.
  const isEcho = {
    copy: createKeyRoadEcho(),
    move: createKeyRoadEcho(),
    compress: createKeyRoadEcho(),
    extract: createKeyRoadEcho(),
  }

  function run(operation: DialogOperation): void {
    const active = deps.getActive()
    if (deps.moveOnly && operation !== 'move') return
    if (operation === 'extract' && !deps.offersExtract) return
    if (operation !== active) {
      deps.changeOperation(operation)
      // The box's new text has to be in the field before anything is selected in it.
      flushSync()
      // Where the text stays (copy and move, say), so do the selection and focus.
      if (deps.keepsText({ from: active, to: operation })) return
    }
    const input = deps.getInput()
    if (!input) return
    const wasFocused = document.activeElement === input
    input.focus()
    const text = { value: input.value, lastNameIs: deps.getLastNameIs() }
    const current = { start: input.selectionStart ?? 0, end: input.selectionEnd ?? 0 }
    const steps = operation === active && wasFocused
    selectInBox(input, steps ? nextDestinationSelection(text, current) : nameSelection(text))
  }

  function press(operation: DialogOperation): void {
    if (deps.isLocked()) return
    if (waiting) waiting.push(operation)
    else run(operation)
  }

  return {
    /** Takes an operation key; `false` when the keypress is something else. */
    handleKey(event: KeyboardEvent): boolean {
      const operation = operationOf(event)
      if (operation === null) return false
      claimKey(event)
      if (!isEcho[operation]('keyboard')) press(operation)
      return true
    },
    /**
     * Focuses the box, selects its whole path, and runs the keys that waited for that. Once: the
     * mount calls it, and so does a confirm that beats the mount to it.
     */
    settle(): void {
      if (!waiting) return
      const operations = waiting
      waiting = null
      const input = deps.getInput()
      input?.focus()
      input?.select()
      for (const operation of operations) run(operation)
    },
    /** Answers the same keys when the native menu's accelerator takes them first. Returns the release. */
    claimMenus(): () => void {
      const releases = OPERATIONS.map((operation) =>
        claimMenuCommand(OPERATION_COMMANDS[operation], () => {
          if (menuKeyIsText(OPERATION_COMMANDS[operation])) return false
          if (!isEcho[operation]('menu')) press(operation)
          return true
        }),
      )
      return () => {
        for (const release of releases) release()
      }
    },
  }
}
