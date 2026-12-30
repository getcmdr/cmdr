/**
 * The "skip system clutter files" choice (#314, #1305, #1416): how the `fileOperations.osJunkFiles`
 * setting turns into the copy, move, and compress dialog's toggle and link, and into what
 * an operation sends. The backend owns the rest: which names match (one merged set on every
 * OS: macOS's `.DS_Store` and `._*`, Windows' `Thumbs.db` and friends, Linux's `.nfs*` and
 * `.fuse_hidden*`; `cmdr_fs::os_junk_files`), and leaving them out of every walk, the totals, and a move's source.
 *
 * The toggle is always a one-off override: flipping it never writes the setting. Only the
 * link opens the setting row.
 */

import type { OsJunkFiles } from '#lib/tauri-commands/index.js'
import type { OsJunkFilesPolicy } from '#lib/settings/types.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'

/** The setting the toggle starts from and its link opens. */
export const OS_JUNK_FILES_SETTING = 'fileOperations.osJunkFiles' as const

/** Whether the toggle starts ticked: only a `skip` default ticks it; `ask` starts it off. */
export function osJunkToggleStartsOn(policy: OsJunkFilesPolicy): boolean {
  return policy === 'skip'
}

/** What a confirm sends for the toggle's state. */
export function osJunkFilesFor(skip: boolean): OsJunkFiles {
  return skip ? 'skip' : 'include'
}

/** What an operation sends when nobody saw the toggle (skipped confirmation, an MCP start
 *  with no dialog): the toggle's starting state, so `ask` includes them. */
export function defaultOsJunkFiles(policy: OsJunkFilesPolicy): OsJunkFiles {
  return osJunkFilesFor(osJunkToggleStartsOn(policy))
}

/**
 * The link beside the toggle: an offer to stop asking, or the default it starts from. `null` for the
 * offer in a dialog that opened to ask something else (`asksWhy`, a pasted move in doubt): "Don't ask
 * again" would read as about that question, which comes back by design.
 */
export function osJunkLinkKey(policy: OsJunkFilesPolicy, asksWhy = false): MessageKey | null {
  switch (policy) {
    case 'include':
      return 'fileOperations.transferDialog.osJunkFiles.includingByDefault'
    case 'skip':
      return 'fileOperations.transferDialog.osJunkFiles.skippingByDefault'
    // `ask`, and anything a hand-edited settings file could hold: the dialog asks.
    default:
      return asksWhy ? null : 'fileOperations.transferDialog.osJunkFiles.dontAskAgain'
  }
}

/** Opens Settings at the junk-files row. Imported lazily, like the
 *  attach-email link's: a static import would pull the settings window's Tauri surface into
 *  every dialog's module graph. */
export async function openOsJunkFilesSetting(): Promise<void> {
  const { openSettingsWindow, settingAnchorId } = await import('#lib/settings/settings-window.js')
  // The section path is the setting's registered home (`definitions/behavior.ts`).
  await openSettingsWindow(
    'transfer-dialog',
    ['Behavior', 'Navigation & file ops'],
    settingAnchorId(OS_JUNK_FILES_SETTING),
  )
}
