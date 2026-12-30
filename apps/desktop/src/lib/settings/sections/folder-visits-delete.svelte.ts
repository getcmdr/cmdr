/**
 * Deleting what Cmdr keeps about which folders the person opened: ask, delete, say how it went.
 * The dialog is `DeleteFolderVisitsDialog.svelte`.
 */

import { getAppLogger } from '#lib/logging/logger.js'
import { deleteAllFolderVisits } from '#lib/tauri-commands/index.js'

const log = getAppLogger('settings')

export interface FolderVisitsDelete {
  /** Whether the confirmation is up. */
  readonly asking: boolean
  readonly deleting: boolean
  /** How the last delete went, until the next one starts. */
  readonly outcome: 'deleted' | 'notAll' | null
  open: () => void
  cancel: () => void
  confirm: () => Promise<void>
}

export function createFolderVisitsDelete(): FolderVisitsDelete {
  let asking = $state(false)
  let deleting = $state(false)
  let outcome = $state<FolderVisitsDelete['outcome']>(null)

  return {
    get asking() {
      return asking
    },
    get deleting() {
      return deleting
    },
    get outcome() {
      return outcome
    },
    open: () => {
      outcome = null
      asking = true
    },
    cancel: () => {
      if (!deleting) asking = false
    },
    confirm: async () => {
      if (deleting) return
      deleting = true
      try {
        outcome = (await deleteAllFolderVisits()) === null ? 'deleted' : 'notAll'
      } catch (error: unknown) {
        log.warn('deleting the opened folders didn’t get through: {error}', { error })
        outcome = 'notAll'
      } finally {
        deleting = false
        asking = false
      }
    },
  }
}
