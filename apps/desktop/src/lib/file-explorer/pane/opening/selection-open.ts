/**
 * Enter with several files selected (#2192), and Browse inside's key (⌘↓) on a plain file, which does
 * what Enter does there.
 *
 * With `behavior.enterOpensSelection` off, the default, it's the pane's ordinary Enter on the
 * cursor's row, in the same tick; the first press the setting would have changed also raises a
 * once-ever notice pointing to it. With it on, every selected file opens, each app started once
 * with its files (`file_system::open_selection` groups and launches them).
 *
 * **The selection opens only when Enter would hand every row of it, and the cursor's, to an
 * app.** A folder, an archive Enter browses or asks about, or a file inside an archive (Cmdr's
 * viewer shows those) anywhere among them, and Enter acts on the cursor's row alone, as ever.
 * The cursor's row needn't be selected: selecting by keyboard leaves the cursor one row past.
 *
 * Rows no other app can open by their path (a phone's, a server's, in a search-results pane that
 * mixes them) are left out and named in the message; with nothing else selected, Enter does what
 * it does today, which says why. ❌ Nothing is fetched to a temp file, as for one file.
 */

import type { FileEntry } from '../../types'
import type { ActivationKind } from './entry-activation'
import type { SelectedEntriesWant } from './selected-entries'
import { openSelection, type ClosedFile } from '#lib/tauri-commands/index.js'
import { getSetting, setSetting } from '#lib/settings/index.js'
import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { rowHasFileOnThisMac } from '../volume/row-capabilities'
import { askToOpenMany } from './open-many-prompt.svelte'
import { OPENING_TOAST_ID, OPENING_TOAST_MS } from './opening-toast'
import SelectionHintToastContent from './SelectionHintToastContent.svelte'
import SelectionProblemsToastContent from './SelectionProblemsToastContent.svelte'

const log = getAppLogger('fileExplorer')

/** Above this many files, Enter asks first: more than anyone opens without meaning to. */
export const ASK_ABOVE_FILES = 20

/** The most files one Enter opens, asked or not. Also the most rows it reads. */
export const MAX_FILES_AT_ONCE = 1000

export interface SelectionOpenDeps {
  /** How many rows are selected; `..` can't be. */
  getSelectedCount: () => number
  /** The selected rows in the pane's order (`selected-entries.ts`), `null` when they never settled. */
  readSelectedEntries: (want: SelectedEntriesWant) => Promise<FileEntry[] | null>
  /** The volume the ROWS live on. */
  getVolumeId: () => string
  /** What Enter does on a row, as far as its listing says. */
  activationOf: (entry: FileEntry) => ActivationKind
  /** Whether Enter hands the row to an app, after the looks only a press may take. */
  goesToAnApp: (entry: FileEntry) => Promise<boolean>
  /** The pane's ordinary Enter on one row. */
  openCursorEntry: (entry: FileEntry) => void
}

/** What a selection comes to when all of it is files for apps. */
interface Files {
  /** Paths other apps can open, in the pane's order. */
  open: string[]
  unreachable: ClosedFile[]
}

export interface SelectionOpen {
  /** Enter with the cursor on `entry`. Never throws: every outcome worth a word is a toast. */
  open: (entry: FileEntry) => Promise<void>
}

export function createSelectionOpen(deps: SelectionOpenDeps): SelectionOpen {
  /** A second Enter while one is still opening its files (a held key) would open them twice. */
  let opening = false

  async function open(entry: FileEntry): Promise<void> {
    const selectionMayOpen = deps.getSelectedCount() > 1 && entry.name !== '..' && deps.activationOf(entry) === 'launch'
    if (!selectionMayOpen) {
      deps.openCursorEntry(entry)
      return
    }
    if (!getSetting('behavior.enterOpensSelection')) {
      deps.openCursorEntry(entry)
      await pointToTheSettingOnce(entry)
      return
    }
    if (opening) return
    opening = true
    try {
      await openAll(entry)
    } finally {
      opening = false
    }
  }

  async function openAll(entry: FileEntry): Promise<void> {
    const count = deps.getSelectedCount()
    const volumeId = deps.getVolumeId()
    const entries = await deps.readSelectedEntries({ limit: MAX_FILES_AT_ONCE, quiet: false })
    // The rows never settled, and the read said so. Opening the cursor's file alone would look
    // like the setting is off.
    if (entries === null) return
    const files = (await deps.goesToAnApp(entry)) ? await filesForApps(entries, volumeId) : null
    if (files === null || files.open.length === 0) {
      deps.openCursorEntry(entry)
      return
    }
    if (count > MAX_FILES_AT_ONCE) {
      addToast(tString('fileExplorer.openSelection.tooMany', { maxText: formatInteger(MAX_FILES_AT_ONCE) }), {
        ...nextStepToast(OPENING_TOAST_ID),
        level: 'info',
      })
      return
    }
    if (files.open.length > ASK_ABOVE_FILES && !(await askToOpenMany(files.open.length))) return
    announceOpening(files.open.length)
    const closed = [...files.unreachable, ...(await launch(files.open, volumeId))]
    if (closed.length > 0) explainClosed(closed, entries.length)
  }

  /** The selection as files for apps, or `null` when Enter wouldn't launch every one of its rows. */
  async function filesForApps(entries: FileEntry[], volumeId: string): Promise<Files | null> {
    if (entries.some((entry) => deps.activationOf(entry) !== 'launch')) return null
    const files: Files = { open: [], unreachable: [] }
    for (const entry of entries) {
      if (!rowHasFileOnThisMac(volumeId, entry.path)) {
        files.unreachable.push({ path: entry.path, reason: { type: 'notOnThisMac' } })
        continue
      }
      if (!(await deps.goesToAnApp(entry))) return null
      files.open.push(entry.path)
    }
    return files
  }

  /**
   * The once-ever notice, only for a press the setting would have changed, so the flag isn't
   * spent on someone it wouldn't help. The flag is stamped as the notice goes UP, like every
   * hint's, and Settings > Advanced brings it back.
   */
  async function pointToTheSettingOnce(entry: FileEntry): Promise<void> {
    if (getSetting('behavior.enterOpensSelectionHintSeen')) return
    try {
      const volumeId = deps.getVolumeId()
      // The notice says the cursor's file opened, so it has to be one that could.
      if (!rowHasFileOnThisMac(volumeId, entry.path) || !(await deps.goesToAnApp(entry))) return
      const entries = await deps.readSelectedEntries({ limit: MAX_FILES_AT_ONCE, quiet: true })
      const files = entries && (await filesForApps(entries, volumeId))
      if (!files || files.open.length < 2) return
    } catch (error) {
      log.warn('Not pointing to the Enter setting, the selection didn’t read: {error}', { error })
      return
    }
    // The other pane's press may have raised it meanwhile.
    if (getSetting('behavior.enterOpensSelectionHintSeen')) return
    setSetting('behavior.enterOpensSelectionHintSeen', true)
    addToast(SelectionHintToastContent, {
      id: 'enter-opens-selection-hint',
      level: 'info',
      dismissal: 'persistent',
      once: true,
    })
  }

  return { open }
}

function announceOpening(count: number): void {
  addToast(tString('fileExplorer.openSelection.opening', { count, countText: formatInteger(count) }), {
    id: OPENING_TOAST_ID,
    dismissal: 'transient',
    timeoutMs: OPENING_TOAST_MS,
  })
}

async function launch(paths: string[], volumeId: string): Promise<ClosedFile[]> {
  try {
    return (await openSelection(paths, volumeId)).stayedClosed
  } catch (error) {
    log.warn('Opening a selection of {count} got no answer: {error}', { count: paths.length, error })
    return paths.map((path) => ({ path, reason: { type: 'notOpened' } }))
  }
}

/** The one message for everything that stayed closed, in the "Opening…" toast's place. */
function explainClosed(closed: ClosedFile[], total: number): void {
  addToast(SelectionProblemsToastContent, {
    id: OPENING_TOAST_ID,
    level: 'warn',
    dismissal: 'persistent',
    props: { closed, total },
  })
}
