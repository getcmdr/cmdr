/**
 * The web link to one setting: what "Copy link to this setting" puts on the clipboard. The page
 * behind it opens Cmdr's Settings at that row. The contract is
 * https://github.com/getcmdr/cmdr/issues/2420.
 *
 * ❗ Only the last segment means anything: the exact `SettingId`. The section names before it are
 * decoration for human eyes, so a section rename never breaks a link already out there, and nothing
 * may ever read them back.
 */

import { getSettingDefinition } from './settings-registry'
import type { SettingId } from './types'

/** The web link, not `cmdr://`: some sites and mail apps drop links with a custom scheme. */
const SETTINGS_WEB_LINK = 'https://getcmdr.com/go/settings'

/** A section path as link segments: lowercase, each run of other characters one `-`, none at the ends. */
export function linkDecoration(section: readonly string[]): string[] {
  return section
    .map((name) =>
      name
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-|-$/g, ''),
    )
    .filter((segment) => segment !== '')
}

/**
 * The link to `id`, decorated with its registry `section`: the setting's one home, also for a row
 * mirrored on a second page.
 */
export function settingWebLink(id: SettingId): string {
  return [SETTINGS_WEB_LINK, ...linkDecoration(getSettingDefinition(id)?.section ?? []), id].join('/')
}
