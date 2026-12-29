/**
 * What a person presses while a file command of theirs waits before its dialog or start: for the
 * source rows to settle (up to `ROW_SETTLE_BUDGET_MS`), the home-folder guard, a cloud check, the
 * clipboard, or a pre-fill.
 *
 * "F6, Enter" is muscle memory for anyone from Total Commander. Left alone, that Enter
 * reached the pane while the dialog wasn't up yet and OPENED the selected files
 * (ERR-MESYQ), and an Escape stopped nothing. So every such command runs through `run`, and
 * while it waits the explorer's key dispatch offers every key here first (`hold`).
 *
 * - Escape ends the press: nothing opens, nothing starts. It wins over Enter, whichever came
 *   first: the person's last word was "no". A command after it is a new press.
 * - Enter confirms the transfer dialog, and the delete one while it's a trash. Every other
 *   command only keeps it from the pane: nobody confirms a permanent delete, or a name, unseen.
 * - F2 is the Enter that starts in the background, for the two dialogs that have that key (the
 *   transfer and the delete one). The first of the two wins. For any other command it's
 *   `file.rename`, which `holdOperation` drops.
 * - A second command never starts a second press. A copy, move, compress, or extract for a waiting transfer
 *   is held, and its dialog runs it as if pressed there (F5, F6 opens on Move); any other pair
 *   (F5 then F8, F8 twice) drops the second. ❌ Never turn one kind into another. Held as COMMANDS,
 *   off the dispatch core, which already dropped the native menu's echo of the key.
 * - An operation after an Enter or F2 is dropped: it would change what that confirmed.
 * - What's typed for New folder and New file is the name (`typedName`), as if typed over the field's
 *   selected pre-fill: Backspace edits it, and what follows an Enter is dropped.
 * - Every other key (arrows, ⌘↩, letters for another command, …) goes on to the pane as before. A
 *   press that isn't a transfer takes Enter and Escape under Shift too, which can still be down from
 *   ⇧F8; that Enter confirms nothing.
 * - An agent's or a guarded command neither holds nor is held.
 */

import { claimMenuCommand } from '#lib/commands/menu-claims.js'
import { startsInBackground } from '#lib/file-operations/background-by-default.js'
import { isStartInBackgroundKey, swallowHeldKeyRepeat } from '#lib/file-operations/start-in-background-key.js'
import type { DialogOperation, QueuedConfirmKey } from '#lib/file-operations/write-operation-types.js'
import { isMacOS } from '#lib/platform/index.js'
import { menuKeyIs } from '#lib/shortcuts/text-combos.js'
import type { Initiator } from '#lib/tauri-commands/index.js'
import { shouldDropCrossSourceDuplicate } from '../../../../routes/(main)/dispatch-dedup'
import { isPrintableKey } from '../type-to-jump/type-to-jump-keys'
import { operationStartIsBlocked } from './operation-start-gate'

/** The dialogs that take more than an Escape from the wait. `'name'` is New folder's and New file's. */
type OpensDialog = 'transfer' | 'delete' | 'name'

/** What one press held. */
export interface HeldPress {
  key?: QueuedConfirmKey | 'Escape'
  /** In the order pressed. Empty under an Escape, and for a press that opens no transfer dialog. */
  operations: DialogOperation[]
  /** Typed for New folder or New file. Empty when Backspace took it all; absent when nothing was typed. */
  typedName?: string
}

/** The typed name as the prop the New folder and New file dialogs open on. */
export function queuedName({ typedName }: HeldPress): { typedName?: string } {
  return typedName === undefined ? {} : { typedName }
}

/** The held Enter or F2 as the prop a dialog confirms on (an Escape never reaches one). */
export function queuedConfirm({ key }: HeldPress): { queuedKey?: QueuedConfirmKey } {
  return key === undefined || key === 'Escape' ? {} : { queuedKey: key }
}

/** What the transfer dialog gets: the Enter or F2, and the operation keys in order. */
export function queuedForTransfer(held: HeldPress): {
  queuedKey?: QueuedConfirmKey
  queuedOperations?: DialogOperation[]
} {
  return { ...queuedConfirm(held), ...(held.operations.length > 0 ? { queuedOperations: held.operations } : {}) }
}

/** The command `run` waits with. */
export interface FileCommandPress {
  /** `isPersonAtKeyboard`, or `true` for a command only a person's gesture reaches. */
  byPerson: boolean
  /** The operation this command is in the transfer dialog, if it is one. */
  operation?: DialogOperation
  /** The dialog it opens, when that takes held keys. `operation` implies `'transfer'`; a drop has no operation of its own. */
  opens?: OpensDialog
}

/** A command's own side of its wait. */
export interface WaitingPress {
  /**
   * Ends the wait. Asked once, right before the dialog opens or the operation starts: what the
   * person held for it, or `null` when it mustn't go on, because they pressed Escape or because
   * another dialog came up meanwhile (which a toast says).
   */
  goOn: () => HeldPress | null
  /** Ends the wait too, whatever dialog is open: `true` when an Escape ended it, so nobody needs telling why. */
  isCalledOff: () => boolean
}

export interface PendingPressKeys {
  /**
   * Runs a command that waits, holding what's pressed meanwhile. Answers `start`'s answer, or
   * `false` when the command belonged to a press already waiting. Whatever is still held when
   * `start` ends (a refusal, a guard's alert) is dropped.
   */
  run: (press: FileCommandPress, start: (waiting: WaitingPress) => Promise<boolean>) => Promise<boolean>
  /**
   * Starts holding keys for one press; a newer press takes over from an older one.
   * Returns the press's finish: it stops the holding and answers what was held, once.
   */
  begin: (press: { opens?: OpensDialog }) => () => HeldPress
  /**
   * True when a waiting press took this keydown, so the caller claims it. ❗ Not `take`: the
   * WebKit floor scan matches calls by name, and `take` is `Iterator.prototype.take` (Safari 18.4).
   */
  hold: (e: KeyboardEvent) => boolean
  /** True when a press is waiting, so this command (`null` for one the transfer dialog has no key for) starts nothing itself. */
  holdOperation: (operation: DialogOperation | null) => boolean
}

/** Whether a person at the keyboard pressed this, rather than an agent or a guarded start. */
export function isPersonAtKeyboard(args: { initiator: Initiator; mcpRequestId?: string; guard?: boolean }): boolean {
  return args.initiator === 'user' && args.mcpRequestId === undefined && !args.guard
}

/** An agent's press: nobody types behind it. */
const NOBODY_WAITS: WaitingPress = { goOn: () => ({ operations: [] }), isCalledOff: () => false }

/** A press while it waits: what it held so far, and for which dialog. */
type WaitingKeys = HeldPress & { opens?: OpensDialog }

/** Whether the dialog has the F2 that confirms and starts in the background (`isStartInBackgroundKey`). */
function hasBackgroundKey(opens: OpensDialog | undefined): boolean {
  return opens === 'transfer' || opens === 'delete'
}

/** Whether a held Enter starts it with no progress dialog to take the rest of the press. */
function confirmsInBackground(opens: OpensDialog | undefined): boolean {
  return hasBackgroundKey(opens) && startsInBackground('main')
}

/** Whether ⌥ typed this character, as macOS layouts do (`@` is ⌥2 on the Swedish one). Elsewhere Alt is the menus'. */
function isTypedWithOption(e: KeyboardEvent): boolean {
  return isMacOS() && e.altKey && !e.metaKey && !e.ctrlKey && e.key.length === 1
}

/** Edits the waiting name the way the field would. `false` for a key that types nothing. */
function holdForName(press: HeldPress, e: KeyboardEvent): boolean {
  const erases = e.key === 'Backspace' && !e.metaKey && !e.ctrlKey && !e.altKey
  if (!erases && !isPrintableKey(e) && !isTypedWithOption(e)) return false
  if (press.key === undefined) {
    const typed = press.typedName ?? ''
    press.typedName = erases ? typed.slice(0, -1) : typed + e.key
  }
  return true
}

export function createPendingPressKeys(): PendingPressKeys {
  /** The press holding keys right now, or null while none waits. */
  let current: WaitingKeys | null = null

  function begin({ opens }: { opens?: OpensDialog }): () => HeldPress {
    const press: WaitingKeys = { operations: [], opens }
    current = press
    const releaseMenu = hasBackgroundKey(opens) ? claimMenuRename() : undefined
    let finished = false
    return () => {
      const answer: HeldPress = {
        ...(press.key ? { key: press.key } : {}),
        ...queuedName(press),
        operations: press.operations,
      }
      if (finished) return { operations: [] }
      finished = true
      releaseMenu?.()
      if (current !== press) return press.key === 'Escape' ? answer : { operations: [] }
      current = null
      return answer
    }
  }

  /**
   * Holds an F2, whichever road it came by. Its auto-repeat goes too: with the dialog skipped, or
   * already confirmed, the rest of a long press would open the rename editor.
   */
  function holdBackgroundStart(): boolean {
    if (current === null || current.key === 'Escape' || !hasBackgroundKey(current.opens)) return false
    swallowHeldKeyRepeat('F2')
    current.key ??= 'F2'
    return true
  }

  /** The keys only some dialogs take: the F2 of a transfer or a trash, and the letters of a name. */
  function holdForDialog(press: WaitingKeys, e: KeyboardEvent): boolean {
    if (press.key === 'Escape') return false
    if (press.opens === 'name') return holdForName(press, e)
    if (!isStartInBackgroundKey(e) || !hasBackgroundKey(press.opens)) return false
    // Noted with the dispatch core's dedup, which this keydown never reaches: it then drops the
    // menu's half of the same press, even one that lands after the wait. The other way round, this
    // is the echo, maybe of an F2 the press before this one took.
    return shouldDropCrossSourceDuplicate('file.rename', 'keyboard') || holdBackgroundStart()
  }

  /**
   * F2 is also File > Rename's accelerator, which can reach us in place of the keydown. Rebound, the
   * menu's Rename is some other key (or a click), which `holdOperation` drops.
   */
  function claimMenuRename(): () => void {
    return claimMenuCommand('file.rename', () => menuKeyIs('file.rename', 'F2') && holdBackgroundStart())
  }

  function holdOperation(operation: DialogOperation | null): boolean {
    if (current === null || current.key === 'Escape') return false
    if (current.opens === 'transfer' && operation !== null && current.key === undefined) {
      current.operations.push(operation)
    }
    return true
  }

  return {
    begin,
    holdOperation,
    async run({ byPerson, operation, opens = operation && 'transfer' }, start) {
      if (!byPerson) return start(NOBODY_WAITS)
      if (holdOperation(operation ?? null)) return false
      const finish = begin({ opens })
      try {
        return await start({
          goOn: () => {
            const held = finish()
            return held.key === 'Escape' || operationStartIsBlocked() ? null : held
          },
          isCalledOff: () => finish().key === 'Escape',
        })
      } finally {
        finish()
      }
    },
    hold(e) {
      if (current === null) return false
      if (holdForDialog(current, e)) return true
      if (e.metaKey || e.ctrlKey || e.altKey) return false
      if (e.shiftKey && current.opens === 'transfer') return false
      if (e.key === 'Escape') {
        current.key = 'Escape'
        current.operations = []
        return true
      }
      if (e.key === 'Enter') {
        // Like F2's (`holdBackgroundStart`): started in the background, the rest of a long press would open a file.
        if (confirmsInBackground(current.opens)) swallowHeldKeyRepeat('Enter')
        if (!e.shiftKey || current.opens === 'name') current.key ??= 'Enter'
        return true
      }
      return false
    },
  }
}
