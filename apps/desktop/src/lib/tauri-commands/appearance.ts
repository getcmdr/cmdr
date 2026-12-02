// Appearance / system-environment wrappers: typed `on*` event listeners over the
// `tauri-specta` `events.*` helpers, plus one-shot reads of OS appearance/accessibility state.

import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent } from './ipc-types'

export const getAccentColor = forwardIpc(() => commands.getAccentColor)

export const getDisplayAccessibility = forwardIpc(() => commands.getDisplayAccessibility)

/**
 * Reads just the macOS "reduce transparency" state, for the window openers that pick a
 * native material before the window exists.
 */
export async function getShouldReduceTransparency(): Promise<boolean> {
  return (await commands.getDisplayAccessibility()).reduceTransparency
}

export const getGlassTintAmount = forwardIpc(() => commands.getGlassTintAmount)

export const getSystemTextSizeMultiplier = forwardIpc(() => commands.getSystemTextSizeMultiplier)

export const getLocalizedSystemStrings = forwardIpc(() => commands.getLocalizedSystemStrings)

export const getOsLocales = forwardIpc(() => commands.getOsLocales)

export const onAccentColorChanged = listenEvent(() => events.accentColorChanged)

export const onSystemTextSizeChanged = listenEvent(() => events.systemTextSizeChanged)

export const onOsLocalesChanged = listenEvent(() => events.osLocalesChanged)

export const onDisplayAccessibilityChanged = listenEvent(() => events.displayAccessibilityChanged)

export const onGlassTintChanged = listenEvent(() => events.glassTintChanged)
