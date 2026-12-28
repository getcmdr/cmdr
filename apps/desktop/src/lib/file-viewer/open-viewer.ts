import { LogicalPosition } from '@tauri-apps/api/dpi'

import {
  countOpenViewers,
  readMainRect,
  readMonitors,
  readSavedRect,
  resolveViewerRect,
  type Rect,
} from '#lib/window-positioning.js'
import { getMessage } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { viewerRegisterStepOrigin } from '#lib/tauri-commands/index.js'
import { shownName } from '#lib/path/escape.js'
import { lastName } from '#lib/path/grammar.js'
import { reportWindowMaterial, themeCreationFill } from '#lib/child-window-material.js'

const log = getAppLogger('viewer')

const VIEWER_WIDTH = 800
const VIEWER_HEIGHT = 600
/**
 * The narrowest a viewer window gets: the toolbar's labelled buttons ("Search ⌘F", "Tail F") and its pickers
 * all fit beside the macOS traffic-light gutter. A saved frame narrower than this opens widened to it.
 */
const VIEWER_MIN_WIDTH = 720
const VIEWER_MIN_HEIGHT = 300

/**
 * Monotonic per-session counter for cascading viewer windows from main while no
 * frame is saved yet. Reset on app launch (module-scope). Wraps inside
 * `cascadeFromMain` so a long session doesn't march viewers off the screen.
 */
let cascadeIndex = 0

/**
 * Where a new viewer opens: the frame the user last gave a viewer (#1604; the backend records it,
 * shared by every viewer, across launches), cascaded while other viewers are open, clamped to a
 * connected monitor. With nothing saved, cascade the default size from main's top-left. `null`
 * when neither is there, so the caller falls back to Tauri's `center: true`. `resolveViewerRect`
 * has the rules.
 */
async function resolveViewerFrame(): Promise<Rect | null> {
  const [main, monitors, saved, openViewers] = await Promise.all([
    readMainRect(),
    readMonitors(),
    readSavedRect('viewer'),
    countOpenViewers(),
  ])
  const size = { width: VIEWER_WIDTH, height: VIEWER_HEIGHT }
  const rect = resolveViewerRect({ size, main, monitors, saved, openViewers, cascadeIndex })
  if (!saved && main) cascadeIndex++
  return rect
}

/** The pane row a viewer opens from. */
export interface ViewerStepOrigin {
  listingId: string
  /** The file's name, as the listing spells it. */
  name: string
  /** The names of the selected files to step through; left out, it's every file of the folder. */
  among?: string[]
}

interface OpenViewerOptions {
  tail?: boolean
  logView?: boolean
  stepOrigin?: ViewerStepOrigin
}

/**
 * Says which listing the window steps through. ❗ Before the window exists: it asks which ways it
 * can step as soon as it's up. The file opens whatever comes of this.
 */
async function registerStepOrigin(label: string, origin: ViewerStepOrigin | undefined): Promise<void> {
  if (!origin) return
  try {
    await viewerRegisterStepOrigin(label, origin.listingId, origin.name, origin.among ?? null)
  } catch (error) {
    log.warn('The viewer won’t step through its folder: {error}', { error })
  }
}

/**
 * Opens a file viewer window for the given file path. Multiple viewers can be open at
 * once. `volumeId` is the volume the file lives on (`'root'` for the local drive); it
 * rides the URL to the viewer so a file inside a `.zip` on a remote parent (direct
 * SMB / MTP) is previewed by pulling the entry through that volume. `tail` opens the
 * viewer in tail mode, parked at the end of the file, for a live view of a growing log. `logView` shows Cmdr's own log
 * the way a person reads it: log markers hidden, each marked value as itself. `stepOrigin` is the
 * pane listing the file was opened from, which N and P then step through; leave it out for a file
 * that comes from anywhere else (a search result, a link).
 */
export async function openFileViewer(
  filePath: string,
  volumeId = 'root',
  { tail = false, logView = false, stepOrigin }: OpenViewerOptions = {},
): Promise<void> {
  const { WebviewWindow } = await import('@tauri-apps/api/webviewWindow')
  const { decorateChildWindowTitle, isE2eRun, orderChildWindowToBackInE2e } = await import('#lib/app-mode.js')
  const { scheduleShowFallback } = await import('#lib/child-window-show.js')

  // Use a unique label per viewer instance (timestamp-based)
  const label = `viewer-${String(Date.now())}`
  const encodedPath = encodeURIComponent(filePath)
  const encodedVolume = encodeURIComponent(volumeId)

  // E2E suites open viewer windows repeatedly; stealing OS focus each time
  // makes the host machine unusable while tests run. The plugin reaches the
  // webview over a Unix socket, so it doesn't need OS focus to drive the DOM.
  const isE2e = isE2eRun()

  const [rect] = await Promise.all([resolveViewerFrame(), registerStepOrigin(label, stepOrigin)])

  const creationFill = themeCreationFill()
  const win = new WebviewWindow(label, {
    url: `/viewer?path=${encodedPath}&volume=${encodedVolume}${tail ? '&tail=1' : ''}${logView ? '&log=1' : ''}`,
    title: decorateChildWindowTitle(shownName(lastName(filePath)) || getMessage('viewer.window.fallbackTitle')),
    width: Math.max(rect?.width ?? VIEWER_WIDTH, VIEWER_MIN_WIDTH),
    height: rect?.height ?? VIEWER_HEIGHT,
    minWidth: VIEWER_MIN_WIDTH,
    minHeight: VIEWER_MIN_HEIGHT,
    ...(rect ? { x: rect.x, y: rect.y } : { center: true }),
    resizable: true,
    minimizable: true,
    maximizable: true,
    closable: true,
    focus: !isE2e,
    // Created hidden; the viewer page shows it, sliding in, once it's ready
    // (`#lib/child-window-show`). E2E keeps the immediate show.
    visible: isE2e,
    // Mirror the main window's overlay title bar (see `tauri.macos.conf.json`):
    // traffic-light position `{ x: 9, y: 17 }` and a hidden title. The viewer toolbar
    // owns the title-bar row, so the picker rows sit inline with the close/min/max
    // buttons on macOS. Keep these values in sync with `tauri.macos.conf.json`.
    titleBarStyle: 'overlay',
    trafficLightPosition: new LogicalPosition(9, 17),
    hiddenTitle: true,
    // A theme's opaque background, so the window shows no frame of the house color.
    ...creationFill,
  })
  reportWindowMaterial(label, true, creationFill.backgroundColor ?? null)
  if (!isE2e) scheduleShowFallback(label)
  // E2E: push the window behind everything so a run's viewers don't pop in front
  // of the developer's work. No-op outside E2E. See `orderChildWindowToBackInE2e`.
  void orderChildWindowToBackInE2e(win)
}
