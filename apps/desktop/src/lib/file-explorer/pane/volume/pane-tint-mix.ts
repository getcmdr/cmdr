/**
 * The pane's volume tint as CSS: a `color-mix()` over the pane's own canvas, whose shares the
 * dark and Increase contrast blocks in `app.css` raise. Apart from `volume-tint.svelte.ts` so
 * code that only needs the formula doesn't pull in the volume and settings stores.
 */
import type { VolumeTintColor } from '#lib/settings/types.js'

/** The background of a pane tinted `tint`. */
export function paneTintMix(tint: Exclude<VolumeTintColor, 'none'>): string {
  return `color-mix(in oklch, var(--color-pane-base-bg) var(--pane-tint-bg-pct, 90%), var(--color-tint-${tint}) var(--pane-tint-fg-pct, 10%))`
}
