/**
 * The compare window's one persisted choice: whether it opens in the aligned layout ("Align
 * changes", `compare.alignChanges`; its default lives in `lib/settings/definitions/viewer.ts`).
 *
 * The compare window is a restricted window (no store capability, `lib/settings/DETAILS.md` §
 * Restricted-window mode): it reads the backend's settings snapshot (`RestrictedWindowSettings`)
 * and persists through the typed allowlist (`RestrictedWindowPersistableSetting`, mirrored in
 * `RESTRICTED_PERSISTABLE_SETTINGS`), both of which carry `compare.alignChanges`.
 */
import { getSetting, setSetting } from '#lib/settings/index.js'

export function readAlignChanges(): boolean {
  return getSetting('compare.alignChanges')
}

export function writeAlignChanges(on: boolean): void {
  setSetting('compare.alignChanges', on)
}
