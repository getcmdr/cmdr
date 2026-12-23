/**
 * System accent color integration.
 *
 * Reads the macOS system accent color from the Rust backend on startup
 * and listens for live changes when the user updates their accent color
 * in System Settings. Applies the color based on the user's "App color"
 * setting: either the macOS system accent or the Cmdr brand gold.
 *
 * --color-system-accent is always set to the system color (for the
 * settings preview). --color-accent is set based on the user's choice.
 * When 'cmdr-gold' is selected, the inline --color-accent is removed
 * so the CSS fallback in app.css takes effect.
 *
 * Where the OS names the shade its own controls fill with (Windows' WinUI
 * ramp), --color-accent-fill and --color-accent-fill-fg carry it for the
 * current color scheme, and the Windows control tokens fill with it
 * (`app-controls-windows.css`). macOS and Linux name none, so neither is set.
 *
 * A painting custom theme is the FIRST source (`#lib/theme`): its own `accent`
 * wins over the setting, and `accent = "system"` follows the OS accent whatever
 * the setting says, unless a managed policy pins `appearance.appColor`. Under a
 * theme the scheme is the theme's (a forcing `appearance` decides), and the
 * field selection fill is picked against the theme's concrete `background` and
 * the selection ink completion picked (`themeFieldColors`). The theme module
 * paints first and then calls back here, on its first apply and on every
 * scheme flip, so these reads always see the new theme.
 */

import { type UnlistenFn } from '@tauri-apps/api/event'
import { getAccentColor, onAccentColorChanged } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { clearDirectoryIconCache } from '#lib/icon-cache.js'
import { getSetting, onSpecificSettingChange } from '#lib/settings/index.js'
import { mixSrgb, readableFgOn, textSelectionFill, withAlpha } from '#lib/utils/srgb-mix.js'
import { focusRingShade, tierAccent, tierFloor } from '#lib/utils/accent-contrast.js'
import { measureAccentSurfaces, TIER_SCOPES } from '#lib/accent-surfaces.js'
import { onDisplayAccessibilityApplied } from '#lib/display-accessibility.js'
import type { AccentFill, SystemAccent } from '#lib/ipc/bindings.js'
import { onThemePainted, paintsDarkNow, themeAccent, themeFieldColors } from '#lib/theme/theme.js'

const log = getAppLogger('accent-color')

let unlisten: UnlistenFn | undefined
let unlistenSetting: (() => void) | undefined
let unlistenThemePainted: (() => void) | undefined
let unlistenDisplayOptions: (() => void) | undefined
let lastSystemColor: string | undefined
let lastSystemFill: AccentFill | undefined

// Resting Cmdr gold per scheme. Must mirror `--color-accent` in `app.css`.
// When the user picks "Cmdr gold" we don't write `--color-accent` and let the
// CSS fallback win, but the *derived* tokens still need a concrete hex to
// compute against — same source values, kept in sync here.
const CMDR_GOLD_LIGHT = '#d4a006'
const CMDR_GOLD_DARK = '#ffc206'

function isDarkMode(): boolean {
  return typeof window !== 'undefined' && paintsDarkNow()
}

/** Where the accent comes from now: a painting theme's color, the OS accent, or Cmdr gold (the CSS fallback). */
type AccentSource = { kind: 'color'; hex: string } | { kind: 'system'; hex: string } | { kind: 'gold' }

function accentSource(): AccentSource {
  const theme = themeAccent()
  if (theme?.kind === 'color') return theme
  const wantsSystem = theme?.kind === 'system' || getSetting('appearance.appColor') === 'system'
  if (wantsSystem && lastSystemColor) return { kind: 'system', hex: lastSystemColor }
  return { kind: 'gold' }
}

function activeAccentHex(): string {
  const source = accentSource()
  if (source.kind !== 'gold') return source.hex
  return isDarkMode() ? CMDR_GOLD_DARK : CMDR_GOLD_LIGHT
}

function applySystemAccentPreview(accent: SystemAccent): void {
  document.documentElement.style.setProperty('--color-system-accent', accent.hex)
  lastSystemColor = accent.hex
  lastSystemFill = accent.fill ?? undefined
}

/**
 * Writes `--color-accent-fill` / `--color-accent-fill-fg` when the OS names the shade its own
 * controls fill with (Windows: `AccentDark1` light, `AccentLight2` dark), else removes them so the
 * Windows control tokens fall back to `--color-accent` / `--color-accent-fg`. The text on the fill
 * is WinUI's fixed `TextOnAccentFillColorPrimary`: white in light, black in dark. Only under the
 * system accent: Cmdr gold has no OS shades.
 */
function applyAccentFill(): void {
  const root = document.documentElement.style
  if (lastSystemFill && accentSource().kind === 'system') {
    const dark = isDarkMode()
    root.setProperty('--color-accent-fill', dark ? lastSystemFill.dark : lastSystemFill.light)
    root.setProperty('--color-accent-fill-fg', dark ? '#000000' : '#ffffff')
  } else {
    root.removeProperty('--color-accent-fill')
    root.removeProperty('--color-accent-fill-fg')
  }
}

/**
 * Writes the accent-derived tokens (`--color-accent-hover`, `-subtle`, `-text`,
 * `-selection`, `-ring`) and the App tiers' accents and floors (`--color-tier-accent-*`, `--tier-floor-*`) as concrete sRGB hex/rgba on `:root`.
 *
 * Why: those tokens are defined in `app.css` as `color-mix(...)` expressions.
 * macOS 12 Monterey still ships with Safari 15.x in the wild, and Tauri's
 * WKWebView tracks the system Safari — `color-mix()` arrived in 16.2,
 * `color-mix(in oklch, …)` in 16.4. On old WebKit a `color-mix()` declaration
 * is invalid → the variable goes unset → the primary-button hover background
 * falls through to a black-looking transparent. Computing the result here
 * gives every user a real color regardless of WebKit version, and the values
 * land before any paint that depends on them.
 *
 * Re-run whenever the accent color, the theme, Increase contrast, or `prefers-color-scheme` changes; the mix
 * shares differ slightly per scheme.
 */
function applyDerivedAccentTokens(): void {
  const root = document.documentElement.style
  const accent = activeAccentHex()
  const dark = isDarkMode()
  // Foreground text on top of `--color-accent` (primary buttons, selected
  // sidebar items, etc.). Picks black or white based on the accent's
  // luminance — was a fixed `#1a1a1a` in app.css, which failed AA on Apple
  // Blue (the default macOS accent) and Apple Purple. `readableFgOn` picks
  // whichever of black/white gives higher contrast against the active accent,
  // mirrored in the contrast-checker's accent matrix
  // (`scripts/check-a11y-contrast/accent_matrix.go`).
  const fg = readableFgOn(accent)
  root.setProperty('--color-accent-fg', fg)
  // Hover: shift away from the readable-fg color so contrast holds (and
  // often improves) on hover. For accents that take BLACK text (gold,
  // yellow, orange, green, red, blue, …) hover lightens by 15% white;
  // dark mode by 10% (less luminance headroom). For accents that take
  // WHITE text (Apple Purple is the only one today) hover DARKENS by
  // 15%/10% instead — lightening a dark-text-on-purple bg makes white
  // text drop below AA, which is what the accent matrix was flagging.
  const hoverPct = dark ? 0.1 : 0.15
  const hoverTowards = fg === '#000000' ? '#ffffff' : '#000000'
  root.setProperty('--color-accent-hover', mixSrgb(accent, hoverTowards, hoverPct))
  // Subtle: same alpha in both schemes.
  root.setProperty('--color-accent-subtle', withAlpha(accent, 0.15))
  // Text-on-bg, by the canvas it sits on, not the scheme (a theme can paint a
  // dark canvas in light mode; the house canvas always matches its scheme):
  //   - a light canvas mixes 65% black (already-dark accent on light surfaces,
  //     ≥4.5:1 against `--color-bg-primary` / `--color-bg-secondary`).
  //   - a dark canvas lightens the accent by 45% toward white: the raw accent
  //     works for the bright Cmdr gold (#ffc206) and the brighter Apple
  //     accents, but Apple Purple (#a54fa7) on `#1e1e1e` is only 3.4:1. The
  //     mix lifts it above AA (and clears the APCA Lc-45 floor for purple
  //     accent-text), while leaving the already-bright accents readable.
  //     Stays gold-ish for gold, paler-but-still-purple for purple, etc.
  const field = fieldColors(dark)
  const darkCanvas = readableFgOn(field.field) === '#ffffff'
  root.setProperty(
    '--color-accent-text',
    darkCanvas ? mixSrgb(accent, '#ffffff', 0.45) : mixSrgb(accent, '#000000', 0.65),
  )
  // Text selection in fields: an opaque accent shade at 3:1 on the field and 4.5:1 under its text.
  root.setProperty('--color-accent-selection', textSelectionFill(accent, field))
  // The keyboard focus ring: the accent, shaded only as far as 3:1 needs on every surface.
  // Measured after `--color-accent-subtle` is written, since a tinted row is one of them.
  const on = measureAccentSurfaces(dark)
  root.setProperty('--color-accent-ring', focusRingShade(accent, on.ring))
  // The App palette's tiers: the accent they mix from, darkened to read on a light canvas, and how
  // far each steps toward the muted text to be readable where it's drawn. `app.css` does the
  // mixing, so a scope with nothing to measure (old WebKit, which reads no `color-mix()`) keeps
  // the sheet's own pair.
  for (const scope of TIER_SCOPES) {
    const { muted, surfaces } = on.tiers[scope]
    if (surfaces.length > 0) {
      const shade = tierAccent(accent, surfaces)
      root.setProperty(`--color-tier-accent-${scope}`, shade)
      root.setProperty(`--tier-floor-${scope}`, `${String(tierFloor(shade, muted, surfaces))}%`)
    } else {
      root.removeProperty(`--color-tier-accent-${scope}`)
      root.removeProperty(`--tier-floor-${scope}`)
    }
  }
}

/** `--color-bg-primary` / `--color-text-on-selection` per scheme. Must mirror `app.css`. */
const FIELD_COLORS = {
  light: { field: '#ffffff', text: '#1a1a1a' },
  dark: { field: '#1e1e1e', text: '#e8e8e8' },
}

/**
 * The field and text colors a text selection sits between: a painting theme's concrete `background`
 * and `text` (its tokens resolve to `color-mix()` strings or `#rrggbbaa`, which this can't read),
 * else what `app.css` resolves to now.
 */
function fieldColors(dark: boolean): { field: string; text: string } {
  const theme = themeFieldColors()
  if (theme) return theme
  const fallback = dark ? FIELD_COLORS.dark : FIELD_COLORS.light
  const css = getComputedStyle(document.documentElement)
  const field = css.getPropertyValue('--color-bg-primary').trim()
  const text = css.getPropertyValue('--color-text-on-selection').trim()
  const isHex = (v: string) => /^#[0-9a-f]{6}$/i.test(v)
  return { field: isHex(field) ? field : fallback.field, text: isHex(text) ? text : fallback.text }
}

function applyAccentForCurrentSetting(): void {
  const source = accentSource()
  if (source.kind !== 'gold') {
    document.documentElement.style.setProperty('--color-accent', source.hex)
    log.debug('Applied {kind} accent color: {hex}', { kind: source.kind, hex: source.hex })
  } else {
    // Remove inline override: CSS fallback (Cmdr gold) takes effect
    document.documentElement.style.removeProperty('--color-accent')
    log.debug('Removed accent override, using CSS fallback (Cmdr gold)')
  }
  applyDerivedAccentTokens()
  applyAccentFill()
}

/**
 * Fetches the system accent color and applies it based on the user's
 * "App color" setting, then listens for both OS and setting changes.
 * Call once on app startup.
 */
export async function initAccentColor(): Promise<void> {
  // Always seed derived tokens from the resting Cmdr gold first, so the
  // primary-button hover and friends have a real value even if the IPC fails
  // or the user is on the Cmdr-gold (non-system) accent.
  applyDerivedAccentTokens()

  // Recompute after every theme paint: a theme change, and every light/dark flip
  // (the theme module owns the scheme listener, so it paints first and the mix
  // shares, which differ per scheme, read the new scheme and theme). A theme's
  // accent sets `--color-accent` itself, so the whole accent re-applies.
  unlistenThemePainted = onThemePainted(() => {
    applyAccentForCurrentSetting()
  })

  // Increase contrast moves the surfaces and the muted text the derived tokens are fitted to.
  unlistenDisplayOptions = onDisplayAccessibilityApplied(applyDerivedAccentTokens)

  // Load system accent color
  try {
    const accent = await getAccentColor()
    applySystemAccentPreview(accent)
    applyAccentForCurrentSetting()
    log.debug('System accent color loaded: {hex}', { hex: accent.hex })
  } catch (error) {
    log.warn('Could not read system accent color, using CSS fallback: {error}', { error })
  }

  // Listen for OS-level accent color changes
  try {
    unlisten = await onAccentColorChanged((payload) => {
      applySystemAccentPreview(payload.accent)
      applyAccentForCurrentSetting()
      // macOS renders folder icons with the accent color baked in,
      // so we need to flush cached folder bitmaps and re-fetch them.
      void clearDirectoryIconCache()
      log.debug('System accent color changed: {hex}', { hex: payload.accent.hex })
    })
  } catch (error) {
    log.warn('Could not subscribe to accent color changes: {error}', { error })
  }

  // Listen for setting changes
  unlistenSetting = onSpecificSettingChange('appearance.appColor', () => {
    applyAccentForCurrentSetting()
    // Flush folder icon cache since accent color affects folder icons
    void clearDirectoryIconCache()
  })
}

/** Cleans up event listeners. */
export function cleanupAccentColor(): void {
  unlisten?.()
  unlisten = undefined
  unlistenSetting?.()
  unlistenSetting = undefined
  unlistenThemePainted?.()
  unlistenThemePainted = undefined
  unlistenDisplayOptions?.()
  unlistenDisplayOptions = undefined
  lastSystemColor = undefined
  lastSystemFill = undefined
  log.debug('Accent color listeners cleaned up')
}
