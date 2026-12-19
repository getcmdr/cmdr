/**
 * The first-close sheet's state: the backend asks (`background-close-asked`) the first time the
 * main window closes in background mode, and this puts the one-time sheet up and sends the
 * answer. The backend owns the close (`src-tauri/src/background/`): if this never answers, it
 * closes the window anyway two seconds after asking.
 */

import { setSetting } from '#lib/settings/index.js'
import {
  backgroundCloseSheetAnswered,
  backgroundCloseSheetShown,
  onBackgroundCloseAsked,
} from '#lib/tauri-commands/index.js'
import type { UnlistenFn } from '@tauri-apps/api/event'

class BackgroundCloseSheet {
  open = $state(false)

  /** The backend asked: spend the once-ever flag the moment the sheet goes up (a crash while
   *  it's up costs one reading, never a repeat), then tell the backend to wait for the answer. */
  show() {
    this.open = true
    setSetting('behavior.backgroundCloseSheetShown', true)
    void backgroundCloseSheetShown()
  }

  /** "Got it", Escape, or the ×: the window closes and Cmdr keeps running. */
  keepRunning() {
    this.open = false
    void backgroundCloseSheetAnswered(false)
  }

  /** "Quit Cmdr": quit through the gate, which may still ask about running work. */
  quit() {
    this.open = false
    void backgroundCloseSheetAnswered(true)
  }
}

export const backgroundCloseSheet = new BackgroundCloseSheet()

let unlisten: Promise<UnlistenFn> | undefined

/** Starts listening for the backend's ask. Main window only, synchronously at mount: an ask
 *  missed while the rest of the mount awaits would close the window unexplained. */
export function initBackgroundCloseSheet() {
  unlisten ??= onBackgroundCloseAsked(() => {
    backgroundCloseSheet.show()
  })
}

export function cleanupBackgroundCloseSheet() {
  void unlisten?.then((stop) => {
    stop()
  })
  unlisten = undefined
}
