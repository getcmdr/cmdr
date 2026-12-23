import { describe, expect, it } from 'vitest'
import { apcaContrast, focusRingShade, tierAccent, tierFloor } from './accent-contrast'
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

/**
 * Per accent, on the window's surfaces: the accent the App tiers mix from in light mode, and their floor in dark
 * mode. `accent_contrast_test.go` pins the same, with the file list's.
 */
const WINDOW_TIERS: Record<string, [lightAccent: string, darkFloor: number]> = {
  gold: ['#836304', 0],
  blue: ['#0764d1', 58],
  purple: ['#98499a', 62],
  pink: ['#b23972', 46],
  red: ['#b83a3f', 48],
  orange: ['#9d5311', 0],
  yellow: ['#806301', 0],
  green: ['#3c742b', 0],
  graphite: ['#676868', 39],
}
const WINDOW = {
  light: { muted: '#666666', errorBg: '#fef2f2', warning: { ...parseHex('#e65100'), a: 0.1 } },
  dark: { muted: '#c4c4c4', errorBg: '#450a0a', warning: { ...parseHex('#f5a623'), a: 0.15 } },
}
/** Today's muted share of each App size tier, `size-bytes` to `size-tb`, and date tier, `age-old` to `age-fresh`. */
const TIER_SHARES = [85, 70, 55, 40, 0, 90, 70, 45, 0]

describe('tierAccent and tierFloor', () => {
  it.each(Object.entries(WINDOW_TIERS))('make every App tier readable with %s, in both schemes', (name, want) => {
    for (const [scheme, column] of [
      ['light', 0],
      ['dark', 1],
    ] as const) {
      const accent = RINGS[name][column]
      const { muted, errorBg, warning } = WINDOW[scheme]
      const cards = SURFACES[scheme].map((hex) => parseHex(hex))
      const surfaces = [
        ...cards,
        parseHex(errorBg),
        over(warning, cards[0]),
        over({ ...parseHex(accent), a: 0.15 }, cards[0]),
      ]
      const shade = tierAccent(accent, surfaces)
      const floor = tierFloor(shade, parseHex(muted), surfaces)
      expect(shade).toBe(scheme === 'light' ? want[0] : accent)
      expect(floor).toBe(scheme === 'light' ? 0 : want[1])
      for (const share of TIER_SHARES) {
        const tier = parseHex(mixSrgb(shade, muted, Math.max(share, floor) / 100))
        for (const surface of surfaces) {
          expect(contrastRatioRgb(tier, surface)).toBeGreaterThanOrEqual(4.5)
          expect(apcaContrast(tier, surface)).toBeGreaterThanOrEqual(45)
        }
      }
    }
  })

  it('goes by the canvas: a light one darkens the accent, a dark one leaves it to the floor', () => {
    expect(tierAccent('#ffc601', [parseHex('#ffffff')])).not.toBe('#ffc601')
    expect(tierAccent('#a54fa7', [parseHex('#1e1e1e')])).toBe('#a54fa7')
  })

  it('leaves an accent that already reads alone', () => {
    expect(tierAccent('#a54fa7', [parseHex('#ffffff')])).toBe('#a54fa7')
    expect(tierFloor('#a54fa7', parseHex('#666666'), [parseHex('#ffffff')])).toBeLessThanOrEqual(1)
    expect(tierFloor('#ffc206', parseHex('#c4c4c4'), [parseHex('#1e1e1e')])).toBe(0)
  })

  it('is all muted when the muted text itself falls short', () => {
    expect(tierFloor('#ffc601', parseHex('#999999'), [parseHex('#ffffff')])).toBe(100)
  })
})

describe('apcaContrast', () => {
  it('matches the reference values, whichever way the text goes', () => {
    const black = parseHex('#000000')
    const white = parseHex('#ffffff')
    expect(apcaContrast(black, white)).toBeCloseTo(106.04, 1)
    expect(apcaContrast(white, black)).toBeCloseTo(107.88, 1)
    expect(apcaContrast(white, white)).toBe(0)
  })
})
