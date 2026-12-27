/**
 * Open/close seam for the Synchronize folders dialog (⌥⇧F5), like the Operation log's trigger:
 * `$state` lives here because reactive state needs a `.svelte.ts` file, and
 * `routes/(main)/+page.svelte` mounts `SyncDialog` against `syncDialogState.request`.
 *
 * The request is what the dialog opens on: two folders, and for a tool's `propose_sync` the mode
 * and options it named plus who asked (`initiator`, `guard`). The dialog opens its own backend
 * session from it (`sync-state.svelte.ts`) and ends it on close.
 */

import type { CompareOptions, SyncLocation, SyncMode, SyncShowFilters } from '#lib/tauri-commands/sync.js'
import type { Initiator } from '#lib/tauri-commands/index.js'
import type { AdoptedOperationData, ForegroundOperationVerdict } from '#lib/file-explorer/pane/dialogs/dialog-props.js'

/** What the dialog opens on. */
export interface SyncDialogRequest {
  left: SyncLocation
  right: SyncLocation
  /** A tool's mode; a person's ⌥⇧F5 opens with the remembered one (compare-only before the first). */
  mode?: SyncMode
  /** The options a tool named; the rest are the remembered ones, then the defaults. */
  options?: CompareOptions
  /** The show filters the list opens with; the remembered ones when left out. */
  filters?: SyncShowFilters
  /** The id the backend holds a tool's proposal under (`null` for a person's own); the backend credits the run from it. */
  proposal: string | null
  /** Who asked: `user` for ⌥⇧F5, the menu, and the palette. A Start says who started the run. */
  initiator: Initiator
  /** The opening event asked for the started-elsewhere guard (`#lib/ui/started-elsewhere-guard.ts`). */
  guard: boolean
}

/** What the dialog needs from the main window: focus back on close, and the run's progress dialog. */
export interface SyncDialogHost {
  refocus: () => void
  foregroundOperation: (operation: AdoptedOperationData) => ForegroundOperationVerdict
}

export const syncDialogState = $state<{ request: SyncDialogRequest | null }>({ request: null })

/**
 * Opens the dialog on `request`. Idempotent: a menu + keydown double fire of ⌥⇧F5 opens it once,
 * and a request while it's open changes nothing. Answers whether this call opened it.
 */
export function openSyncDialog(request: SyncDialogRequest): boolean {
  if (syncDialogState.request !== null) return false
  syncDialogState.request = request
  return true
}

/** Takes the dialog off screen. Its session ends with it (the dialog's `onDestroy`). */
export function closeSyncDialog(): void {
  syncDialogState.request = null
}
