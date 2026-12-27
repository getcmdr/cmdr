/**
 * Per-pane background tinting: the volume's own color, else its type's.
 *
 * Reactive state slots track `appearance.volumeColors` (one color per volume, `volume-colors.ts`)
 * and `appearance.tint{Local,Smb,Mtp}` (`tintSmb` covers every server kind). `FilePane.svelte` calls
 * `getPaneTintBg(...)` for the volume its path bar names; the call takes that volume's own color,
 * else its kind's, and returns either a `color-mix(...)` expression (modern WebKit) or a
 * precomputed sRGB hex (old WebKit), or `null` when neither is set.
 *
 * Two implementations, picked once at module load:
 * - Modern path: returns the `color-mix(in oklch, ...)` string over the pane
 *   base, `--color-pane-base-bg` (the house `--color-bg-primary`, or a custom
 *   theme's pane background). CSS evaluates it at paint time, so the dark/light
 *   swap, a theme change, and the Increase contrast percentage bump
 *   (`html.increase-contrast`) apply automatically.
 * - Old-WebKit path (Safari < 16.2, common on macOS 12 Monterey): `color-mix()`
 *   doesn't parse, so we read the live CSS vars via `getComputedStyle` and mix
 *   in sRGB ourselves, returning a hex string. A reactive `mediaTick` $state
 *   re-fires `$derived` callers when `prefers-color-scheme` flips or the
 *   `<html>` class list changes (Increase contrast), since CSS no longer
 *   re-evaluates for us.
 *
 * The light/dark switch on the modern path is handled automatically by
 * `--color-pane-base-bg` in `app.css`. Mix percentages flow through
 * `--pane-tint-fg-pct` / `--pane-tint-bg-pct` so dark mode and
 * Increase contrast can each dial it up (10% light → 15% dark; 15%
 * light-contrast → 25% dark-contrast) without touching the call sites.
 */

import { getSetting, onSpecificSettingChange, type VolumeTintColor } from '#lib/settings/index.js'
import { volumeScheme } from '#lib/volume-scheme.js'
import type { LocationCategory } from '#lib/file-explorer/types.js'
import { hasColorMix } from '#lib/utils/webkit-compat.js'
import { dependOn } from '#lib/utils/reactivity.js'
import { mixSrgb } from '#lib/utils/srgb-mix.js'
import { paneTintMix } from './pane-tint-mix.js'
import { parseVolumeColors, type VolumeColor } from './volume-colors.js'

let tintLocal = $state<VolumeTintColor>('none')
let tintSmb = $state<VolumeTintColor>('none')
let tintMtp = $state<VolumeTintColor>('none')
// Replaced whole on every change, so it needs no deep reactivity.
let volumeColors = $state.raw<ReadonlyMap<string, VolumeColor>>(new Map())
// Reactive trigger so `getPaneTintBg`'s `$derived` callers recompute when the
// color scheme or Increase contrast flips. Only meaningful on the old-WebKit
// branch (the modern `color-mix()` string is re-evaluated by CSS at paint).
let mediaTick = $state(0)

let initialized = false
let unsubs: Array<() => void> = []
let mediaListeners: Array<{ mq: MediaQueryList; fn: (e: MediaQueryListEvent) => void }> = []
let rootClassObserver: MutationObserver | undefined

/** Initialise reactive subscriptions. Call once from app startup. */
export function initVolumeTints(): void {
  if (initialized) return
  tintLocal = getSetting('appearance.tintLocal')
  tintSmb = getSetting('appearance.tintSmb')
  tintMtp = getSetting('appearance.tintMtp')
  volumeColors = parseVolumeColors(getSetting('appearance.volumeColors'))
  unsubs.push(
    onSpecificSettingChange('appearance.tintLocal', (v) => {
      tintLocal = v
    }),
    onSpecificSettingChange('appearance.tintSmb', (v) => {
      tintSmb = v
    }),
    onSpecificSettingChange('appearance.tintMtp', (v) => {
      tintMtp = v
    }),
    onSpecificSettingChange('appearance.volumeColors', (v) => {
      volumeColors = parseVolumeColors(v)
    }),
  )
  // Only the JS-mix branch needs to listen to media changes — the CSS-mix
  // branch re-evaluates the `color-mix(...)` string on every paint already.
  if (!hasColorMix && typeof window !== 'undefined') {
    const bump = () => {
      mediaTick++
    }
    const mq = window.matchMedia('(prefers-color-scheme: dark)')
    mq.addEventListener('change', bump)
    mediaListeners.push({ mq, fn: bump })
    // Increase contrast arrives as the `increase-contrast` class (`#lib/display-accessibility`),
    // which raises `--pane-tint-fg-pct`.
    if (typeof MutationObserver !== 'undefined') {
      rootClassObserver = new MutationObserver(bump)
      rootClassObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] })
    }
  }
  initialized = true
}

/** Tear down subscriptions (used by tests and on app shutdown). */
export function cleanupVolumeTints(): void {
  for (const u of unsubs) u()
  unsubs = []
  for (const { mq, fn } of mediaListeners) mq.removeEventListener('change', fn)
  mediaListeners = []
  rootClassObserver?.disconnect()
  rootClassObserver = undefined
  initialized = false
}

export type VolumeKind = 'local' | 'smb' | 'sftp' | 'webdav' | 's3' | 'nfs' | 'mtp' | 'adb' | 'other'

/**
 * Pure classifier: pick the tint bucket for a volume.
 *
 * `other` covers favorites and the synthetic "network" browser view, which
 * don't carry a meaningful "this is a real volume" identity. Those panes
 * stay untinted regardless of settings.
 *
 * `adb` is checked BEFORE `mtp`: both are `mobile_device` volumes, and the
 * category alone can't tell the two transports apart. The two share the
 * `tintMtp` setting (one "mobile device" tint), so the split only matters to
 * callers that key behavior on the transport.
 *
 * ❗ `sftp`, `webdav`, and `s3` are checked BEFORE the `category === 'network'` arm,
 * which every server row also carries. Without that a server pane would be an SMB
 * pane: the SMB capability row, the system-clipboard gate open, and Open terminal
 * firing with an `sftp://` path. All five share the `tintSmb` setting (one
 * "Servers" tint), so the split only matters to behavior.
 *
 * ❗ NFS goes by its id's `nfs-` scheme, ❌ not an `fsType`: an NFS share macOS itself
 * mounted reports `nfs` too, and that one IS an OS mount (local paths, a terminal).
 */
export function volumeKindFor(
  volumeId: string,
  fsType: string | undefined,
  category: LocationCategory | undefined,
): VolumeKind {
  const scheme = volumeScheme(volumeId)
  if (scheme === 'adb' || fsType === 'adb') return 'adb'
  if (scheme === 'mtp' || category === 'mobile_device') return 'mtp'
  if (fsType === 'sftp') return 'sftp'
  if (fsType === 'webdav') return 'webdav'
  if (fsType === 's3') return 's3'
  if (scheme === 'nfs') return 'nfs'
  if (category === 'network' || fsType === 'smbfs') return 'smb'
  if (scheme === 'root' || category === 'main_volume' || category === 'attached_volume' || category === 'cloud_drive') {
    return 'local'
  }
  return 'other'
}

/** Returns the selected tint for a given volume kind (reactive). */
function tintForKind(kind: VolumeKind): VolumeTintColor {
  if (kind === 'local') return tintLocal
  // One "Servers" tint across SMB, SFTP, WebDAV, S3, and NFS. ❌ No fourth setting: three
  // definition sites, a section row, and two parity tests for a color nobody
  // asked to set separately.
  if (kind === 'smb' || kind === 'sftp' || kind === 'webdav' || kind === 's3' || kind === 'nfs') return tintSmb
  if (kind === 'mtp' || kind === 'adb') return tintMtp
  return 'none'
}

/** The color this volume was given in the volume switcher, or `null` for none (reactive). */
export function getVolumeColor(volumeId: string): VolumeColor | null {
  return volumeColors.get(volumeId) ?? null
}

/** The tint a pane on this volume shows: its own color, else its kind's from Settings (reactive). */
function tintFor(
  volumeId: string,
  fsType: string | undefined,
  category: LocationCategory | undefined,
): VolumeTintColor {
  return getVolumeColor(volumeId) ?? tintForKind(volumeKindFor(volumeId, fsType, category))
}

function readCssVar(name: string): string {
  if (typeof window === 'undefined') return ''
  return window.getComputedStyle(document.documentElement).getPropertyValue(name).trim()
}

function parsePercent(value: string, fallback: number): number {
  const match = /^([\d.]+)\s*%$/.exec(value)
  if (!match) return fallback
  return parseFloat(match[1]) / 100
}

/**
 * Old-WebKit JS-side sRGB mix: returns a hex string equivalent to
 * `color-mix(in srgb, --color-bg-primary X%, --color-tint-Y (100-X)%)`.
 *
 * Reads `--color-bg-primary` rather than the pane base: custom themes are off
 * below Safari 16.4, so on this path the pane base is always the house
 * `--color-bg-primary`, and reading the hex source directly doesn't depend on
 * how an old WebKit serializes a `var()` alias.
 *
 * The Cmdr-default uses oklch interpolation, but for the gentle tints we
 * apply (10–25%) the sRGB equivalent is visually indistinguishable, and
 * removing the WebKit-version dependency is worth more than the
 * perceptual-uniformity boost.
 */
function computeTintHex(tint: VolumeTintColor): string | null {
  if (tint === 'none') return null
  const bg = readCssVar('--color-bg-primary')
  const tintHex = readCssVar(`--color-tint-${tint}`)
  if (!bg.startsWith('#') || !tintHex.startsWith('#')) return null
  const fgPct = parsePercent(readCssVar('--pane-tint-fg-pct'), 0.1)
  return mixSrgb(bg, tintHex, fgPct)
}

/**
 * Reactive: returns the `background-color` value for the pane, or `null`
 * when neither this volume nor its kind has a tint.
 *
 * On modern WebKit (the default) the returned string is a `color-mix(...)`
 * expression that CSS re-evaluates on every paint, so the dark/light swap
 * and the Increase contrast bump apply automatically. On old WebKit
 * (`color-mix()` unsupported), we precompute a hex string via
 * `getComputedStyle` and re-fire reactivity through `mediaTick` whenever a
 * relevant media query flips.
 */
export function getPaneTintBg(
  volumeId: string,
  fsType: string | undefined,
  category: LocationCategory | undefined,
): string | null {
  const tint = tintFor(volumeId, fsType, category)
  if (tint === 'none') return null
  if (hasColorMix) {
    return paneTintMix(tint)
  }
  // Touch the reactive trigger so $derived callers recompute on media flips.
  dependOn(mediaTick)
  return computeTintHex(tint)
}

/**
 * Reactive: returns the active tint name for a pane (`"red"`, `"amber"`, …)
 * or `null` when no tint is set. Mirrors `getPaneTintBg` but exposes the
 * name rather than the CSS value, so callers can wire `data-pane-tint` on
 * `.file-pane` for selectors that need to react to "tinted vs. not."
 * The selection-fg fallback rule in `app.css` uses this attribute.
 */
export function getPaneTintName(
  volumeId: string,
  fsType: string | undefined,
  category: LocationCategory | undefined,
): VolumeTintColor | null {
  const tint = tintFor(volumeId, fsType, category)
  if (tint === 'none') return null
  // Touch the reactive trigger for the old-WebKit path so callers stay
  // reactive to media flips (same rationale as `getPaneTintBg`).
  if (!hasColorMix) dependOn(mediaTick)
  return tint
}
