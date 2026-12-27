/**
 * The state a boolean setting control needs, shared by `SettingSwitch` and the
 * controls outside Settings that write a setting too (onboarding's, a toast's):
 * the registry label, the current value kept in sync with external resets, and
 * the write-through `set`. Call it during component init; the `onMount` inside
 * binds to the calling component.
 *
 * `confirmChange` puts a question between the click and the write: the control shows the
 * new position while it's up, and goes back, storing nothing, on a no (or when the
 * question couldn't be asked).
 */

import { onMount } from 'svelte'
import {
  getSetting,
  setSetting,
  getSettingDefinition,
  onSpecificSettingChange,
  type SettingId,
  type SettingsValues,
} from '#lib/settings/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('settings')

export interface BooleanSetting {
  /** The registry label, falling back to the id for an unregistered setting. */
  readonly label: string
  readonly checked: boolean
  set: (next: boolean) => void
}

/** Whether a change may go ahead. Resolves `true` at once for the direction that needs no question. */
export type ConfirmChange = (next: boolean) => Promise<boolean>

export function useBooleanSetting(id: SettingId, confirmChange?: ConfirmChange): BooleanSetting {
  const label = getSettingDefinition(id)?.label ?? id

  let checked = $state(getSetting(id) as boolean)

  const write = (next: boolean) => {
    setSetting(id, next as SettingsValues[typeof id])
  }

  // Subscribe to setting changes (for external resets)
  onMount(() => {
    return onSpecificSettingChange(id, (newValue) => {
      checked = newValue as boolean
    })
  })

  return {
    label,
    get checked() {
      return checked
    },
    set: (next: boolean) => {
      checked = next
      if (!confirmChange) {
        write(next)
        return
      }
      void confirmChange(next)
        .catch((error: unknown) => {
          log.warn('Could not ask before changing {id}, keeping it: {error}', { id, error })
          return false
        })
        .then((confirmed) => {
          if (confirmed) write(next)
          else checked = getSetting(id) as boolean
        })
    },
  }
}
