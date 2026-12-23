/**
 * Measures the surfaces the accent is drawn on, as the engine paints them now: a theme's tokens
 * are `color-mix()` formulas and `getPropertyValue` hands those back unresolved, so each surface
 * goes on a hidden element's `background-color` and its computed color is read back, all inserted,
 * read, and removed in one synchronous pass.
 *
 * What each list holds is mirrored in `scripts/check-a11y-contrast/accent_contrast.go`.
 */

import { paneTintMix } from '#lib/file-explorer/pane/volume/pane-tint-mix.js'
import { VOLUME_TINT_COLORS } from '#lib/settings/types.js'
import { over, parseComputedColor, type Rgba } from '#lib/theme/computed-color.js'
import { parseHex, type Rgb } from '#lib/utils/srgb-mix.js'

/** The house colors, for an engine whose computed style doesn't read (jsdom). Must mirror `app.css`. */
const HOUSE = {
  light: {
    primary: '#ffffff',
    secondary: '#f5f5f5',
    tertiary: '#e8e8e8',
    dialog: '#ebebeb',
    errorBg: '#fef2f2',
    muted: '#666666',
    paneMuted: '#595959',
  },
  dark: {
    primary: '#1e1e1e',
    secondary: '#2a2a2a',
    tertiary: '#333333',
    dialog: '#232323',
    errorBg: '#450a0a',
    muted: '#c4c4c4',
    paneMuted: '#c9c9c9',
  },
}

/** Where the App palette's tiers are drawn: `--tier-floor-<scope>` in `app.css`. */
export const TIER_SCOPES = ['window', 'pane', 'pane-tinted', 'cursor'] as const
export type TierScope = (typeof TIER_SCOPES)[number]

/** The surfaces one scope's tiers sit on, and the muted text they step toward there. */
export interface TierGround {
  muted: Rgb
  surfaces: Rgb[]
}

export interface AccentSurfaces {
  /**
   * What a focus ring meets: the page first, cards, raised fills, dialogs, and an accent-tinted
   * row in a dialog (a listbox's active option draws its ring inside that tint).
   */
  ring: Rgb[]
  tiers: Record<TierScope, TierGround>
}

/** The computed color of each named CSS color, or `null` for one that doesn't read. */
function readColors<Name extends string>(colors: Record<Name, string>): Record<Name, Rgba | null> {
  const names = Object.keys(colors) as Name[]
  const host = document.createElement('div')
  host.style.setProperty('display', 'none')
  const probes = names.map((name) => {
    const probe = document.createElement('div')
    probe.style.setProperty('background-color', colors[name])
    host.append(probe)
    return probe
  })
  document.documentElement.append(host)
  try {
    const read = probes.map((probe) => parseComputedColor(getComputedStyle(probe).backgroundColor))
    return Object.fromEntries(names.map((name, i) => [name, read[i]])) as Record<Name, Rgba | null>
  } finally {
    host.remove()
  }
}

/** Measures every surface now. Call it once the accent and `--color-accent-subtle` are written: some tint with them. */
export function measureAccentSurfaces(dark: boolean): AccentSurfaces {
  const house = dark ? HOUSE.dark : HOUSE.light
  const read = readColors({
    primary: 'var(--color-bg-primary)',
    secondary: 'var(--color-bg-secondary)',
    tertiary: 'var(--color-bg-tertiary)',
    dialog: 'var(--color-bg-dialog)',
    errorBg: 'var(--color-error-bg)',
    muted: 'var(--color-text-secondary)',
    paneMuted: 'var(--color-pane-text-muted)',
    pane: 'var(--color-pane-base-bg)',
    warningBg: 'var(--color-warning-bg)',
    subtle: 'var(--color-accent-subtle)',
    stripe: 'var(--color-pane-stripe)',
    cursorUnfocused: 'var(--color-pane-cursor-inactive)',
    cursorFocused: 'var(--color-cursor-active)',
  })
  const tinted = readColors(Object.fromEntries(VOLUME_TINT_COLORS.map((tint) => [tint, paneTintMix(tint)])))

  const opaque = (name: keyof typeof house): Rgb => {
    const color = read[name]
    return color && color.a >= 1 ? color : parseHex(house[name])
  }
  const painted = (layer: Rgba | null, under: Rgb): Rgb[] => (layer && layer.a > 0 ? [over(layer, under)] : [])
  const page = opaque('primary')
  const dialog = opaque('dialog')
  const cards = [page, opaque('secondary'), opaque('tertiary'), dialog]

  const plainPane = read.pane && read.pane.a >= 1 ? read.pane : page
  const tintedPanes = Object.values(tinted).filter((pane): pane is Rgba => pane !== null && pane.a >= 1)
  const restingRows = (pane: Rgb) => [pane, ...painted(read.stripe, pane), ...painted(read.cursorUnfocused, pane)]
  const muted = opaque('muted')
  const paneMuted = opaque('paneMuted')

  return {
    ring: [...cards, ...painted(read.subtle, dialog)],
    tiers: {
      window: {
        muted,
        surfaces: [...cards, opaque('errorBg'), ...painted(read.warningBg, page), ...painted(read.subtle, page)],
      },
      pane: { muted: paneMuted, surfaces: restingRows(plainPane) },
      'pane-tinted': { muted: paneMuted, surfaces: tintedPanes.flatMap(restingRows) },
      cursor: {
        muted: paneMuted,
        surfaces: [plainPane, ...tintedPanes].flatMap((pane) => painted(read.cursorFocused, pane)),
      },
    },
  }
}
