/**
 * Steps an accent to a contrast target against the surfaces it's drawn on, the way
 * `accent-color.ts` needs it per accent, scheme, and theme. Pure math; the surfaces come from
 * `#lib/accent-surfaces`. Mirrored in `scripts/check-a11y-contrast/accent_contrast.go`, which
 * gates the results for every accent: keep the two in sync.
 */

import { contrastRatioRgb, mixSrgb, parseHex, readableFgOn, toHex, type Rgb } from './srgb-mix.js'

/** WCAG 1.4.11's 3:1, a hair past it so rounding can't land under. */
const RING_TARGET = 3.01
/** WCAG 1.4.3's 4.5:1, past it by what 8-bit rounding of a mixed color can take away. */
const TIER_TARGET = 4.55
/**
 * The contrast checker's own floor for any text, APCA's Lc 45, past it by the same rounding. It's
 * the stricter one for a saturated accent on a dark canvas, where WCAG's ratio overrates what's
 * readable.
 */
const TIER_LC_TARGET = 45.4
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

/** APCA's screen luminance, its near-black soft clamp included. */
function apcaLuminance({ r, g, b }: Rgb): number {
  const y = 0.2126729 * (r / 255) ** 2.4 + 0.7151522 * (g / 255) ** 2.4 + 0.072175 * (b / 255) ** 2.4
  return y > 0.022 ? y : y + (0.022 - y) ** 1.414
}

/**
 * APCA's lightness contrast (`apca-w3` 0.1.9) of text over an opaque background, unsigned, 0 to
 * about 108. The checker's `apca.go` is the twin.
 */
export function apcaContrast(text: Rgb, background: Rgb): number {
  const ink = apcaLuminance(text)
  const ground = apcaLuminance(background)
  const contrast = 1.14 * (ground > ink ? ground ** 0.56 - ink ** 0.57 : ink ** 0.62 - ground ** 0.65)
  return contrast < 0.1 ? 0 : (contrast - 0.027) * 100
}

/** Whether `color` clears the tiers' two floors, 4.5:1 and Lc 45, on every surface. */
function readsAsText(color: Rgb, surfaces: readonly Rgb[]): boolean {
  return (
    lowestContrast(color, surfaces) >= TIER_TARGET &&
    surfaces.every((surface) => apcaContrast(color, surface) >= TIER_LC_TARGET)
  )
}

/**
 * The accent the App palette's tiers mix from: on a light canvas, darkened by the fewest whole
 * percent that make it read (4.5:1 and Lc 45) on every surface, which keeps its hue, where a mix
 * with the muted text would gray it. On a dark canvas it stays as is, and `tierFloor` does the
 * stepping. `surfaces[0]` is the canvas.
 */
export function tierAccent(accentHex: string, surfaces: readonly Rgb[]): string {
  const { r, g, b } = surfaces[0]
  if (readableFgOn(toHex(r, g, b)) === '#ffffff') return accentHex
  for (let percent = 0; percent < 100; percent++) {
    const shade = mixSrgb(accentHex, '#000000', percent / 100)
    if (readsAsText(parseHex(shade), surfaces)) return shade
  }
  return '#000000'
}

/**
 * How far the App palette's tiers must step from the accent toward the muted text on `surfaces`:
 * the smallest whole percentage of muted from which every greyer mix clears 4.5:1 and Lc 45 on all of them.
 * 100 when only the plain muted text reads there. `app.css` caps each tier's mix with it. Give it
 * `tierAccent`'s shade: on a light canvas that leaves nothing to step, unless a theme's muted text
 * falls short itself.
 */
export function tierFloor(accentHex: string, muted: Rgb, surfaces: readonly Rgb[]): number {
  const accent = parseHex(accentHex)
  const reads = (percent: number) => {
    const mix = (from: number, to: number) => Math.round(from + ((to - from) * percent) / 100)
    const color = { r: mix(accent.r, muted.r), g: mix(accent.g, muted.g), b: mix(accent.b, muted.b) }
    return readsAsText(color, surfaces)
  }
  let floor = 100
  while (floor > 0 && reads(floor - 1)) floor--
  return floor
}
