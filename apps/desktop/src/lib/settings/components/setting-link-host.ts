/**
 * Whether a `SettingRow` sits inside a `SettingLinkMenu`, through context. A disabled row takes a
 * Tab stop only there: where nothing opens the menu (onboarding), the stop would lead nowhere.
 */

import { getContext, setContext } from 'svelte'

const SETTING_LINK_HOST = Symbol('setting-link-host')

/** Called by `SettingLinkMenu` during init. */
export function provideSettingLinkHost(): void {
  setContext(SETTING_LINK_HOST, true)
}

/** Called by `SettingRow` during init. */
export function hasSettingLinkHost(): boolean {
  return getContext<true | undefined>(SETTING_LINK_HOST) === true
}
