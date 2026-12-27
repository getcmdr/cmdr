/**
 * Each volume's own tint color, picked in its submenu in the volume switcher (#1616). It wins over
 * the per-kind tints in Settings (`volume-tint.svelte.ts` applies both).
 *
 * Stored as one JSON map in the `appearance.volumeColors` setting, keyed by VOLUME ID, the lasting
 * identity favorites, tabs, and picker letters use too: a drive's filesystem UUID, a share's server
 * and name, a phone's serial. So a color survives a remount at another path, and two drives with
 * one name keep their own. Nothing here asks whether the volume is listed: one that's unplugged or
 * offline keeps its color. A saved server that moves to a new address changes its id, which is what
 * `followVolumeColor` is for (`../navigate/server-move-follow.ts`).
 */

import { getSetting, setSetting, VOLUME_TINT_COLORS, type VolumeTintColor } from '#lib/settings/index.js'

/** A color a volume can hold. "No color" is the absence of an entry. */
export type VolumeColor = Exclude<VolumeTintColor, 'none'>

function isVolumeColor(value: unknown): value is VolumeColor {
  return (VOLUME_TINT_COLORS as readonly unknown[]).includes(value)
}

/** The stored map, keeping only entries that hold a color we have. Anything unreadable is no colors. */
export function parseVolumeColors(raw: string): ReadonlyMap<string, VolumeColor> {
  const colors = new Map<string, VolumeColor>()
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return colors
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) return colors
  for (const [volumeId, color] of Object.entries(parsed)) {
    if (isVolumeColor(color)) colors.set(volumeId, color)
  }
  return colors
}

function readColors(): Map<string, VolumeColor> {
  return new Map(parseVolumeColors(getSetting('appearance.volumeColors')))
}

function writeColors(colors: ReadonlyMap<string, VolumeColor>): void {
  setSetting('appearance.volumeColors', JSON.stringify(Object.fromEntries(colors)))
}

/** Gives the volume a color of its own, or with `null` takes it away, back to the tint in Settings. */
export function setVolumeColor(volumeId: string, color: VolumeColor | null): void {
  const colors = readColors()
  if ((colors.get(volumeId) ?? null) === color) return
  if (color === null) colors.delete(volumeId)
  else colors.set(volumeId, color)
  writeColors(colors)
}

/**
 * Carries a color to the id the same place has now. Idempotent across windows: the second finds
 * nothing under the old id.
 */
export function followVolumeColor(oldId: string, newId: string): void {
  if (oldId === newId) return
  const colors = readColors()
  const color = colors.get(oldId)
  if (color === undefined) return
  colors.delete(oldId)
  colors.set(newId, color)
  writeColors(colors)
}
