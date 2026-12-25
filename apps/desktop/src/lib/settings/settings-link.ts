/**
 * Links from outside Cmdr that open Settings at one setting (`cmdr://settings/…/<settingId>`).
 *
 * The backend checks the link's shape (`src-tauri/src/settings_link/`) and hands over the bare ID;
 * this end asks the registry where that setting lives. `DETAILS.md` § "Links from outside Cmdr".
 */

import { getAppLogger } from '#lib/logging/logger.js'
import { getSettingDefinition, settingRendersHere } from './settings-registry'
import { openSettingsWindow, settingAnchorId } from './settings-window'

const log = getAppLogger('settings')

/** Where a link lands: the setting's page, and its row on it. */
interface SettingsLinkTarget {
  section: string[]
  anchor: string
}

let wizardShowing = false
/** The newest link that arrived under the wizard, waiting for it to close. */
let heldLink: { settingId: string | null } | null = null

/**
 * The page and row for `settingId`, or `null` when there's nothing to point at: no ID, one this
 * build doesn't know, a hidden setting, or one this OS has no row for. Settings then opens as it
 * does from the menu. ❌ Never fall back to the setting's `section` alone: a page only another OS
 * has renders blank here.
 */
export function settingsLinkTarget(settingId: string | null): SettingsLinkTarget | null {
  const setting = settingId === null ? undefined : getSettingDefinition(settingId)
  if (!setting || setting.hidden || !settingRendersHere(setting)) return null
  return { section: [...setting.section], anchor: settingAnchorId(setting.id) }
}

/**
 * Opens Settings for a link, now or when onboarding closes. The wizard comes first because a first
 * launch can BE the link: someone installs Cmdr, clicks it, and hasn't accepted the terms yet.
 * Other dialogs don't hold it, as they don't hold the `app.settings` command.
 */
export function receiveSettingsLink(settingId: string | null): void {
  if (wizardShowing) {
    heldLink = { settingId }
    return
  }
  const target = settingsLinkTarget(settingId)
  if (settingId !== null && target === null) {
    log.info('A link names a setting with no row here, so Settings opens as usual')
  }
  openSettingsWindow('external-link', target?.section, target?.anchor).catch((error: unknown) => {
    log.error('Could not open Settings for a link: {error}', { error })
  })
}

/** Mirror the wizard's visibility. Closing it opens a link held while it was up. */
export function setWizardShowingForSettingsLink(showing: boolean): void {
  wizardShowing = showing
  if (showing || !heldLink) return
  const { settingId } = heldLink
  heldLink = null
  receiveSettingsLink(settingId)
}

/** Reset the module's state. For tests only. */
export function resetSettingsLinkForTesting(): void {
  wizardShowing = false
  heldLink = null
}
