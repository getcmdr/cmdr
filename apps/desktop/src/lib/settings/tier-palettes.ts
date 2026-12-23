/**
 * The size and date color palettes ("Size colors", "Date colors"), in every window.
 *
 * `app.css` scopes each palette to a `data-size-colors` / `data-date-colors` attribute on `<html>`,
 * and each window has its own `<html>`, so each window sets both itself. `initWindowSettings()`
 * calls this, which is what covers a new window without it doing anything.
 *
 * `app.html` starts both attributes on their defaults, so a size drawn before the settings are read
 * is plain rather than in `app.css`'s base palette.
 */

import { getSetting, onSpecificSettingChange } from './settings-store'
import type { DateColorsPalette, SizeColorsPalette } from './types'

function applySizeColors(palette: SizeColorsPalette): void {
  document.documentElement.dataset.sizeColors = palette
}

function applyDateColors(palette: DateColorsPalette): void {
  document.documentElement.dataset.dateColors = palette
}

let following = false

/**
 * Applies both stored palettes in this window now and after every change. Call it once the
 * settings are loaded. Idempotent, and lives as long as the window.
 */
export function followTierPalettes(): void {
  if (following) return
  following = true
  applySizeColors(getSetting('appearance.sizeColors'))
  applyDateColors(getSetting('appearance.dateColors'))
  onSpecificSettingChange('appearance.sizeColors', applySizeColors)
  onSpecificSettingChange('appearance.dateColors', applyDateColors)
}
