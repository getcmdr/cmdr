import { LogicalPosition } from '@tauri-apps/api/dpi'

import { cascadeFromMain, clampToMonitor, nearestMonitor, readMainRect, readMonitors } from '#lib/window-positioning.js'
import { getMessage } from '#lib/intl/messages.svelte.js'
import type { CompareInput } from './compare-inputs'

const COMPARE_WIDTH = 1100
const COMPARE_HEIGHT = 700

/** The URL a compare window loads: both files and the volumes they live on, percent-encoded. */
export function compareWindowUrl(left: CompareInput, right: CompareInput): string {
  const params = [
    ['left', left.path],
    ['leftVolume', left.volumeId],
    ['right', right.path],
    ['rightVolume', right.volumeId],
  ]
  return `/compare?${params.map(([key, value]) => `${key}=${encodeURIComponent(value)}`).join('&')}`
}

/**
 * Monotonic per-session counter for cascading compare windows (reset on app launch). Wraps
 * inside `cascadeFromMain`, so a long session doesn't march windows off the screen.
 */
let cascadeIndex = 0

/**
 * Opens a "Compare by content" window for two files. Several can be open at once. Each side's
 * `volumeId` is the volume its file lives on (`'root'` for the local drive), so a file inside a
 * `.zip` on a remote parent is read through that volume. The window opens both files itself
 * (`compare_open`), so a slow side shows its progress there, never here.
 */
export async function openCompareWindow(left: CompareInput, right: CompareInput): Promise<void> {
  const { WebviewWindow } = await import('@tauri-apps/api/webviewWindow')
  const { decorateChildWindowTitle, isE2eRun, orderChildWindowToBackInE2e } = await import('#lib/app-mode.js')
  const { scheduleShowFallback } = await import('#lib/child-window-show.js')

  // A unique label per compare instance (timestamp-based), matched by the `compare-*` capability.
  const label = `compare-${String(Date.now())}`

  // E2E suites open child windows repeatedly; stealing OS focus each time makes the host machine
  // unusable while tests run (the plugin reaches the webview over a Unix socket instead).
  const isE2e = isE2eRun()

  // Cascade from main's top-left so several windows don't pile up. Falls back to Tauri's
  // `center: true` if main isn't open.
  const [main, monitors] = await Promise.all([readMainRect(), readMonitors()])
  const size = { width: COMPARE_WIDTH, height: COMPARE_HEIGHT }
  let rect = main ? cascadeFromMain(main, size, cascadeIndex++) : null
  if (rect) {
    const monitor = nearestMonitor(rect, monitors)
    if (monitor) rect = clampToMonitor(rect, monitor)
  }

  const win = new WebviewWindow(label, {
    url: compareWindowUrl(left, right),
    // Until the page knows both names, the window carries this generic one.
    title: decorateChildWindowTitle(getMessage('compare.window.fallbackTitle')),
    width: COMPARE_WIDTH,
    height: COMPARE_HEIGHT,
    minWidth: 640,
    minHeight: 360,
    ...(rect ? { x: rect.x, y: rect.y } : { center: true }),
    resizable: true,
    minimizable: true,
    maximizable: true,
    closable: true,
    focus: !isE2e,
    // Created hidden; the page shows it, sliding in, once it's ready (`#lib/child-window-show`).
    visible: isE2e,
    // The viewer's overlay title bar, with the same traffic-light position (`tauri.macos.conf.json`).
    titleBarStyle: 'overlay',
    trafficLightPosition: new LogicalPosition(9, 17),
    hiddenTitle: true,
  })
  if (!isE2e) scheduleShowFallback(label)
  // E2E: push the window behind everything so a run's windows don't pop in front of the developer's work.
  void orderChildWindowToBackInE2e(win)
}
