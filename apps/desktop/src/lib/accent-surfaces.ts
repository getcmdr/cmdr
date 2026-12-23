/**
 * Measures the surfaces the accent is drawn on, as the engine paints them now: a theme's tokens
 * are `color-mix()` formulas and `getPropertyValue` hands those back unresolved, so each surface
 * goes on a hidden element's `background-color` and its computed color is read back. One insert,
 * one style read for the lot, one removal, in one synchronous pass.
 *
 * What each list holds is mirrored in `scripts/check-a11y-contrast/accent_contrast.go`.
 */

import { over, parseComputedColor, type Rgba } from '#lib/theme/computed-color.js'
import { parseHex, type Rgb } from '#lib/utils/srgb-mix.js'

/** The house surfaces, for an engine whose computed style doesn't read (jsdom). Must mirror `app.css`. */
const HOUSE = {
  light: { primary: '#ffffff', secondary: '#f5f5f5', tertiary: '#e8e8e8', dialog: '#ebebeb' },
  dark: { primary: '#1e1e1e', secondary: '#2a2a2a', tertiary: '#333333', dialog: '#232323' },
}

/** The computed color of each CSS background, or `null` for one that doesn't read. */
function readBackgrounds(backgrounds: readonly string[]): (Rgba | null)[] {
  const host = document.createElement('div')
  host.style.setProperty('display', 'none')
  const probes = backgrounds.map((background) => {
    const probe = document.createElement('div')
    probe.style.setProperty('background-color', background)
    host.append(probe)
    return probe
  })
  document.documentElement.append(host)
  try {
    return probes.map((probe) => parseComputedColor(getComputedStyle(probe).backgroundColor))
  } finally {
    host.remove()
  }
}

const opaqueOr = (color: Rgba | null, fallback: string): Rgb => (color && color.a >= 1 ? color : parseHex(fallback))

/**
 * What a focus ring meets: the page first, cards, raised fills, dialogs, and an accent-tinted row
 * in a dialog (a listbox's active option draws its ring inside that tint).
 */
export function ringSurfaces(dark: boolean): Rgb[] {
  const house = dark ? HOUSE.dark : HOUSE.light
  const [primary, secondary, tertiary, dialog, subtle] = readBackgrounds([
    'var(--color-bg-primary)',
    'var(--color-bg-secondary)',
    'var(--color-bg-tertiary)',
    'var(--color-bg-dialog)',
    'var(--color-accent-subtle)',
  ])
  const panel = opaqueOr(dialog, house.dialog)
  return [
    opaqueOr(primary, house.primary),
    opaqueOr(secondary, house.secondary),
    opaqueOr(tertiary, house.tertiary),
    panel,
    ...(subtle ? [over(subtle, panel)] : []),
  ]
}
