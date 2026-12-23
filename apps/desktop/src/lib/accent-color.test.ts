import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { initAccentColor, cleanupAccentColor } from './accent-color'
import type { SystemAccent } from '#lib/ipc/bindings.js'
import { contrastRatio, mixSrgb } from '#lib/utils/srgb-mix.js'
import type { ThemeAccent, ThemeFieldColors } from '#lib/theme/theme.js'

// `vi.mock` is hoisted above the imports, so its factory can only reach these through `vi.hoisted`.
interface MockState {
  accent: SystemAccent
  appColor: 'system' | 'cmdr-gold'
  osListener?: (p: { accent: SystemAccent }) => void
  settingListener?: () => void
  /** The painting theme as the theme module answers: its accent, scheme, and field colors. */
  dark: boolean
  themeAccent: ThemeAccent | null
  themeField: ThemeFieldColors | null
  painted?: () => void
  displayOptionsApplied?: () => void
}
const state = vi.hoisted((): MockState => ({
  accent: { hex: '#0078d4', fill: null },
  appColor: 'system',
  dark: false,
  themeAccent: null,
  themeField: null,
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getAccentColor: () => Promise.resolve(state.accent),
  onAccentColorChanged: (handler: (p: { accent: SystemAccent }) => void) => {
    state.osListener = handler
    return Promise.resolve(() => {})
  },
}))
vi.mock('#lib/settings/index.js', () => ({
  getSetting: () => state.appColor,
  onSpecificSettingChange: (_key: string, handler: () => void) => {
    state.settingListener = handler
    return () => {}
  },
}))
vi.mock('#lib/display-accessibility.js', () => ({
  onDisplayAccessibilityApplied: (listener: () => void) => {
    state.displayOptionsApplied = listener
    return () => {
      state.displayOptionsApplied = undefined
    }
  },
}))
vi.mock('#lib/icon-cache.js', () => ({ clearDirectoryIconCache: () => Promise.resolve() }))
// The theme module owns the scheme listener and calls back after each paint (a theme change or a
// light/dark flip), so a flip here is "the module painted, in the new scheme".
vi.mock('#lib/theme/theme.js', () => ({
  onThemePainted: (listener: () => void) => {
    state.painted = listener
    return () => {
      state.painted = undefined
    }
  },
  paintsDarkNow: () => state.dark,
  themeAccent: () => state.themeAccent,
  themeFieldColors: () => state.themeField,
}))

const WINDOWS_BLUE: SystemAccent = { hex: '#0078d4', fill: { light: '#005a9e', dark: '#99ebff' } }

const root = document.documentElement
const token = (name: string) => root.style.getPropertyValue(name)

function switchScheme(toDark: boolean): void {
  state.dark = toDark
  state.painted?.()
}

/** A theme painted: the module wrote its inputs, then called back. */
function paintTheme(accent: ThemeAccent | null, field: ThemeFieldColors | null = null): void {
  state.themeAccent = accent
  state.themeField = field
  state.painted?.()
}

describe('accent color', () => {
  beforeEach(() => {
    state.accent = { hex: '#0078d4', fill: null }
    state.appColor = 'system'
    state.dark = false
    state.themeAccent = null
    state.themeField = null
    state.painted = undefined
  })

  afterEach(() => {
    cleanupAccentColor()
    root.removeAttribute('style')
    vi.unstubAllGlobals()
  })

  it('uses the accent itself and writes no fill where the OS names no shades', async () => {
    await initAccentColor()
    expect(token('--color-accent')).toBe('#0078d4')
    expect(token('--color-accent-fill')).toBe('')
    expect(token('--color-accent-fill-fg')).toBe('')
  })

  it("fills with the OS's light-theme shade and WinUI's white text in the light scheme", async () => {
    state.accent = WINDOWS_BLUE
    await initAccentColor()
    expect(token('--color-accent')).toBe('#0078d4')
    expect(token('--color-accent-fill')).toBe('#005a9e')
    expect(token('--color-accent-fill-fg')).toBe('#ffffff')
  })

  it('switches to the dark-theme shade and black text when the scheme goes dark, no round-trip', async () => {
    state.accent = WINDOWS_BLUE
    await initAccentColor()
    switchScheme(true)
    expect(token('--color-accent-fill')).toBe('#99ebff')
    expect(token('--color-accent-fill-fg')).toBe('#000000')
  })

  it('follows a live OS accent change, shades included', async () => {
    state.accent = WINDOWS_BLUE
    await initAccentColor()
    state.osListener?.({ accent: { hex: '#e81123', fill: { light: '#c50f1f', dark: '#ff99a4' } } })
    expect(token('--color-accent')).toBe('#e81123')
    expect(token('--color-accent-fill')).toBe('#c50f1f')
  })

  it('drops the fill with the accent when the user picks Cmdr gold', async () => {
    state.accent = WINDOWS_BLUE
    await initAccentColor()
    state.appColor = 'cmdr-gold'
    state.settingListener?.()
    expect(token('--color-accent')).toBe('')
    expect(token('--color-accent-fill')).toBe('')
    expect(token('--color-accent-fill-fg')).toBe('')
  })

  it('writes the focus ring as the accent shaded to 3:1, and repaints it with the accent and the scheme', async () => {
    state.accent = { hex: '#ffc601', fill: null }
    await initAccentColor()
    expect(token('--color-accent')).toBe('#ffc601')
    const light = token('--color-accent-ring')
    expect(contrastRatio(light, '#e8e8e8')).toBeGreaterThanOrEqual(3)
    switchScheme(true)
    expect(token('--color-accent-ring')).toBe('#ffc601')
    state.osListener?.({ accent: { hex: '#a54fa7', fill: null } })
    expect(token('--color-accent-ring')).not.toBe('#a54fa7')
    expect(contrastRatio(token('--color-accent-ring'), '#333333')).toBeGreaterThanOrEqual(3)
  })

  it("writes how far the App palette's tiers step to stay readable, per accent and scheme", async () => {
    state.accent = { hex: '#ffc601', fill: null }
    await initAccentColor()
    const percent = (scope: string) => parseInt(token(`--tier-floor-${scope}`), 10)
    // Light: the accent darkens until it reads, so nothing is left to step.
    expect(contrastRatio(token('--color-tier-accent-window'), '#e8e8e8')).toBeGreaterThanOrEqual(4.5)
    expect(contrastRatio(token('--color-tier-accent-pane'), '#ffffff')).toBeGreaterThanOrEqual(4.5)
    expect(percent('window')).toBe(0)
    switchScheme(true)
    expect(token('--color-tier-accent-window')).toBe('#ffc601')
    expect(percent('window')).toBe(0)
    // Dark: a saturated accent stays, and its tiers step toward the muted text.
    state.osListener?.({ accent: { hex: '#a54fa7', fill: null } })
    expect(token('--color-tier-accent-window')).toBe('#a54fa7')
    expect(percent('window')).toBeGreaterThan(50)
  })

  it('refits the ring and the tiers when a display option (Increase contrast) moves the colors', async () => {
    await initAccentColor()
    root.style.removeProperty('--color-accent-ring')
    root.style.removeProperty('--color-tier-accent-window')
    root.style.removeProperty('--tier-floor-window')
    state.displayOptionsApplied?.()
    expect(token('--color-accent-ring')).not.toBe('')
    expect(token('--color-tier-accent-window')).not.toBe('')
    expect(token('--tier-floor-window')).not.toBe('')
    cleanupAccentColor()
    expect(state.displayOptionsApplied).toBeUndefined()
  })

  describe('under a custom theme', () => {
    it("takes the theme's accent over the setting, and recomputes from it", async () => {
      state.appColor = 'cmdr-gold'
      await initAccentColor()
      paintTheme({ kind: 'color', hex: '#4b8fe0' })
      expect(token('--color-accent')).toBe('#4b8fe0')
      expect(token('--color-accent-subtle')).toBe('rgba(75, 143, 224, 0.15)')
    })

    it('follows the OS accent for `accent = "system"`, whatever the setting says', async () => {
      state.appColor = 'cmdr-gold'
      state.accent = WINDOWS_BLUE
      await initAccentColor()
      paintTheme({ kind: 'system' })
      expect(token('--color-accent')).toBe('#0078d4')
      expect(token('--color-accent-fill')).toBe('#005a9e')
    })

    it("draws no OS fill shades on a theme's own accent", async () => {
      state.accent = WINDOWS_BLUE
      await initAccentColor()
      paintTheme({ kind: 'color', hex: '#4b8fe0' })
      expect(token('--color-accent-fill')).toBe('')
    })

    it('goes back to the setting when the theme leaves (or a policy pins the App color)', async () => {
      await initAccentColor()
      paintTheme({ kind: 'color', hex: '#4b8fe0' })
      paintTheme(null)
      expect(token('--color-accent')).toBe('#0078d4')
    })

    it("picks the field selection fill against the theme's concrete colors", async () => {
      await initAccentColor()
      paintTheme({ kind: 'color', hex: '#00aaaa' })
      const house = token('--color-accent-selection')
      paintTheme({ kind: 'color', hex: '#00aaaa' }, { field: '#0000aa', text: '#55ffff' })
      const themed = token('--color-accent-selection')
      expect(themed).not.toBe(house)
      expect(themed).not.toBe('')
    })

    it('lightens the accent text on a dark canvas, even in the light scheme', async () => {
      await initAccentColor()
      paintTheme({ kind: 'color', hex: '#d4a006' }, { field: '#202020', text: '#f0f0f0' })
      expect(token('--color-accent-text')).toBe(mixSrgb('#d4a006', '#ffffff', 0.45))
      paintTheme({ kind: 'color', hex: '#d4a006' }, { field: '#ffffff', text: '#262626' })
      expect(token('--color-accent-text')).toBe(mixSrgb('#d4a006', '#000000', 0.65))
    })

    it("recomputes in the theme's scheme on every paint, flips included", async () => {
      await initAccentColor()
      paintTheme({ kind: 'color', hex: '#4b8fe0' })
      const light = token('--color-accent-text')
      switchScheme(true)
      expect(token('--color-accent-text')).not.toBe(light)
    })
  })
})
