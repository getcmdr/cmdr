import { describe, expect, it } from 'vitest'
import { focusRingShade } from './accent-contrast'
import { contrastRatioRgb, mixSrgb, parseHex } from './srgb-mix'
import { over } from '#lib/theme/computed-color.js'

/** Per accent: its hex (light, dark), and its ring (light, dark). `accent_contrast_test.go` pins the same table. */
const RINGS: Record<string, [light: string, dark: string, ringLight: string, ringDark: string]> = {
  gold: ['#d4a006', '#ffc206', '#a07905', '#ffc206'],
  blue: ['#087aff', '#087aff', '#0875f5', '#087aff'],
  purple: ['#a54fa7', '#a54fa7', '#a54fa7', '#ad5faf'],
  pink: ['#f74f9f', '#f74f9f', '#d44489', '#f74f9f'],
  red: ['#ff5157', '#ff5157', '#da454a', '#ff5157'],
  orange: ['#f6821b', '#f6821b', '#c16615', '#f6821b'],
  yellow: ['#ffc601', '#ffc601', '#a27e01', '#ffc601'],
  green: ['#61bb46', '#61bb46', '#4a8f36', '#61bb46'],
  graphite: ['#8b8c8c', '#8b8c8c', '#7c7d7d', '#8b8c8c'],
}
const SURFACES = {
  light: ['#ffffff', '#f5f5f5', '#e8e8e8', '#ebebeb'],
  dark: ['#1e1e1e', '#2a2a2a', '#333333', '#232323'],
}

/** The house surfaces a ring meets, with the accent-tinted dialog row last, as `ringSurfaces` measures them. */
function surfacesFor(accent: string, scheme: 'light' | 'dark') {
  const surfaces = SURFACES[scheme].map((hex) => parseHex(hex))
  return [...surfaces, over({ ...parseHex(accent), a: 0.15 }, surfaces[3])]
}

describe('focusRingShade', () => {
  it.each(Object.entries(RINGS))('shades %s only as far as 3:1 needs, in both schemes', (_, row) => {
    for (const [accent, ring, scheme] of [
      [row[0], row[2], 'light'],
      [row[1], row[3], 'dark'],
    ] as const) {
      const surfaces = surfacesFor(accent, scheme)
      expect(focusRingShade(accent, surfaces)).toBe(ring)
      for (const surface of surfaces) expect(contrastRatioRgb(parseHex(ring), surface)).toBeGreaterThanOrEqual(3)
    }
  })

  it('leaves an accent that already clears alone', () => {
    expect(focusRingShade('#a54fa7', [parseHex('#ffffff')])).toBe('#a54fa7')
  })

  it('goes by the canvas, not the accent: toward white on a dark one, toward black on a light one', () => {
    const ring = focusRingShade('#3a6ea5', [parseHex('#343434')])
    expect(parseHex(ring).r).toBeGreaterThan(parseHex('#3a6ea5').r)
    expect(parseHex(focusRingShade('#ffc601', [parseHex('#ffffff')])).r).toBeLessThan(255)
  })

  it('ends at black or white when no shade clears', () => {
    expect(focusRingShade('#777777', [parseHex('#ffffff'), parseHex('#777777'), parseHex('#000000')])).toBe('#000000')
  })
})
