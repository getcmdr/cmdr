/**
 * Steps an accent to a contrast target against the surfaces it's drawn on, the way
 * `accent-color.ts` needs it per accent, scheme, and theme. Pure math; the surfaces come from
 * `#lib/accent-surfaces`. Mirrored in `scripts/check-a11y-contrast/accent_contrast.go`, which
 * gates the results for every accent: keep the two in sync.
 */

import { contrastRatioRgb, mixSrgb, parseHex, readableFgOn, toHex, type Rgb } from './srgb-mix.js'

/** WCAG 1.4.11's 3:1, a hair past it so rounding can't land under. */
const RING_TARGET = 3.01
/** How finely the ring's shade is searched. */
const RING_SHADE_STEPS = 200

/** The worst ratio of `color` across `surfaces`. */
function lowestContrast(color: Rgb, surfaces: readonly Rgb[]): number {
  return Math.min(...surfaces.map((surface) => contrastRatioRgb(color, surface)))
}

/**
 * The focus ring's shade: the accent, shaded just until it clears 3:1 on every surface, toward
 * black on a light canvas and toward white on a dark one. `surfaces[0]` is the canvas. An accent
 * that already clears comes back as is.
 */
export function focusRingShade(accentHex: string, surfaces: readonly Rgb[]): string {
  const { r, g, b } = surfaces[0]
  const end = readableFgOn(toHex(r, g, b)) === '#ffffff' ? '#ffffff' : '#000000'
  for (let step = 0; step < RING_SHADE_STEPS; step++) {
    const shade = mixSrgb(accentHex, end, step / RING_SHADE_STEPS)
    if (lowestContrast(parseHex(shade), surfaces) >= RING_TARGET) return shade
  }
  return end
}
