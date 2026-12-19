/**
 * The opener every glass utility-panel window shares: the operation queue
 * (`#lib/file-operations/queue/queue-window`) and the AI activity window
 * (`#lib/activity/activity-window`). Each caller names its label, route, title, sizes, and
 * logger; the mechanics live here once.
 *
 * Open-or-raise a singleton window, position it via `#lib/window-positioning` (saved and on
 * screen, else clamped, else centered on main), apply the `NSVisualEffectView` material (with
 * the Reduce transparency opaque fallback), and use an overlay title bar whose line the page's
 * own title shares with the traffic lights. The opener runs on the MAIN window, which already
 * holds the window-creation and monitor perms (`docs/guides/adding-a-window.md`); each window's
 * own capability file grants only what its page calls.
 *
 * Every Tauri call is awaited in try/catch with a `log.warn`: window perms fail SILENTLY, so a
 * missing grant must surface as a log line, not a dead window. Both paths log at info, so a
 * report saying "the window won't open" says which path ran.
 */

import { WebviewWindow } from '@tauri-apps/api/webviewWindow'
import { LogicalPosition } from '@tauri-apps/api/dpi'
import { Effect, EffectState } from '@tauri-apps/api/window'
import { getShouldReduceTransparency, raiseChildWindow } from '#lib/tauri-commands/index.js'
import type { getAppLogger } from '#lib/logging/logger.js'
import { getEffectiveScale } from '#lib/text-size.svelte.js'
import { decorateChildWindowTitle, isE2eRun, orderChildWindowToBackInE2e } from '#lib/app-mode.js'
import { readMainRect, readMonitors, readSavedRect, resolveChildPosition } from '#lib/window-positioning.js'
import { scheduleShowFallback } from '#lib/child-window-show.js'
import { childWindowEffects, childWindowMaterial, reportWindowMaterial } from '#lib/child-window-material.js'

interface Size {
  width: number
  height: number
}

export interface UtilityPanelWindowSpec {
  /** The Tauri window label, which also keys its saved rect. */
  label: string
  /** The SvelteKit route the window loads. */
  url: string
  /** The translated window title, before the dev/E2E decoration. */
  title: string
  /** Base (text scale = 1) size; the text-size scale multiplies it. */
  baseSize: Size
  /** Base (text scale = 1) minimum size. */
  minSize: Size
  /** The caller's own logger: its category names the window in every line. */
  log: ReturnType<typeof getAppLogger>
}

/** The backend's (NSWorkspace) answer, opaque when it can't be read. */
async function readReduceTransparency(spec: UtilityPanelWindowSpec): Promise<boolean> {
  try {
    return await getShouldReduceTransparency()
  } catch (error) {
    spec.log.warn('Failed to read reduce-transparency; opening opaque: {error}', { error })
    return true
  }
}

/**
 * Opens the window, or raises it if it's already open. The backend's `raiseChildWindow` restores
 * a minimized or hidden one too, which `setFocus()` silently refuses to touch.
 */
export async function openUtilityPanelWindow(spec: UtilityPanelWindowSpec): Promise<void> {
  const { label, log } = spec
  // E2E suites re-open windows many times; stealing OS focus each time makes the host machine
  // unusable while tests run. The plugin drives the webview over a socket, so it doesn't need
  // OS focus.
  const takesFocus = !isE2eRun()

  try {
    const existing = await WebviewWindow.getByLabel(label)
    if (existing) {
      log.info('Raising the existing window')
      if (takesFocus) await raiseChildWindow(label)
      return
    }
  } catch (error) {
    log.warn('Failed to raise the existing window: {error}', { error })
    return
  }

  log.info('Creating the window')

  const scale = getEffectiveScale()
  const width = spec.baseSize.width * scale
  const height = spec.baseSize.height * scale

  const [main, monitors, saved] = await Promise.all([readMainRect(), readMonitors(), readSavedRect(label)])
  const rect = main ? resolveChildPosition({ size: { width, height }, main, monitors, saved }) : null

  // See-through over the macOS material, or opaque where there is none or Reduce transparency
  // is on (`#lib/child-window-material`). A failed read opens it opaque, with a log line.
  const { glass, backgroundColor, themeFill } = await childWindowMaterial(() => readReduceTransparency(spec))

  const win = new WebviewWindow(label, {
    url: spec.url,
    title: decorateChildWindowTitle(spec.title),
    width: rect?.width ?? width,
    height: rect?.height ?? height,
    minWidth: spec.minSize.width * scale,
    minHeight: spec.minSize.height * scale,
    ...(rect ? { x: rect.x, y: rect.y } : { center: true }),
    resizable: true,
    minimizable: true,
    closable: true,
    decorations: true,
    focus: takesFocus,
    // Created hidden; the page shows it, sliding in, once it's ready (`#lib/child-window-show`).
    // E2E keeps the immediate show.
    visible: !takesFocus,
    // Translucent glass backdrop via the macOS `NSVisualEffectView` material where `glass` says
    // so (else opaque). Requires `tauri/macos-private-api` (enabled in `Cargo.toml`).
    transparent: glass,
    backgroundColor,
    // Overlay title bar with the traffic lights where the main window has them, so the page
    // paints its title on their line like a native window title. `hiddenTitle` keeps the OS from
    // painting the window title text.
    titleBarStyle: 'overlay',
    hiddenTitle: true,
    trafficLightPosition: new LogicalPosition(9, 17),
  })
  // Rust repaints an opaque one's fill on later theme changes, and never touches a glass one.
  reportWindowMaterial(label, !glass, themeFill)

  // A refused creation doesn't throw here: it arrives afterwards as `tauri://error`, so without
  // this a missing grant leaves no trace at all.
  void win.once('tauri://error', (event) => {
    log.warn("Couldn't create the window: {error}", { error: event.payload })
  })
  if (takesFocus) scheduleShowFallback(label)

  // Apply the `NSVisualEffectView` material AFTER creation (the `windowEffects` creation option
  // drops silently in this Tauri version; `setEffects` is the reliable IPC path, gated by
  // `core:window:allow-set-effects` in each window's capability file). UnderWindowBackground
  // reads as a clean utility "HUD-ish" panel, the macOS convention for a transfer or activity
  // manager, and follows the window's active state. Radius matches `--radius-window`.
  if (glass) {
    void win.once('tauri://created', () => {
      void win
        .setEffects({
          effects: childWindowEffects(Effect.UnderWindowBackground),
          state: EffectState.FollowsWindowActiveState,
          radius: 16,
        })
        .catch((error: unknown) => {
          log.warn('Failed to apply the material to the window: {error}', { error })
        })
    })
  }

  // E2E: push the window behind everything so a run's windows don't pop in front of the
  // developer's work. No-op outside E2E.
  void orderChildWindowToBackInE2e(win)
}
