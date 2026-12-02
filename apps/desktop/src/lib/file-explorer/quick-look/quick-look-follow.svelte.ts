/**
 * Quick Look cursor-follow: while the Quick Look panel is open, push the path
 * under the focused pane's cursor to the backend on every cursor move, pane
 * switch, or navigation — plus a companion effect that dismisses the panel when
 * the focused pane drops into an error state. Lifted out of `DualPaneExplorer`
 * into a `*.svelte.ts` factory owning both reactive `$effect`s and its debounce
 * timer.
 *
 * Created synchronously during component init (the `initListingDiffSync` pattern)
 * so the effects get Svelte's tracking context; `cleanup()` clears the pending
 * timer from `onDestroy`.
 */

import { quickLookSetPath } from '#lib/tauri-commands/index.js'
import { closeFromPaneError, quickLookState } from '#lib/file-explorer/quick-look/quick-look-state.svelte.js'
import { showQuickLookTooLarge } from '#lib/file-explorer/quick-look/quick-look-too-large.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { rowHasFileOnThisMac } from '../pane/volume/volume-capabilities'
import type { FilePaneAPI } from '../pane/types'

const log = getAppLogger('fileExplorer')

const QUICK_LOOK_FOLLOW_DEBOUNCE_MS = 100

/**
 * A file with no file of its own on this Mac (inside an archive, on a phone or server)
 * costs a copy-out (up to the Quick Look size limit) before the panel can show it, so the
 * cursor has to rest a little longer before we ask: stepping through a zip or a phone's
 * photos shouldn't pull every file on the way. The backend also stops a pull the next
 * request overtakes.
 */
const QUICK_LOOK_FOLLOW_COPY_OUT_DEBOUNCE_MS = 300

export interface QuickLookFollowDeps {
  getFocusedPane: () => 'left' | 'right'
  getPaneRef: (pane: 'left' | 'right') => FilePaneAPI | undefined
  getPaneVolumeId: (pane: 'left' | 'right') => string
}

export interface QuickLookFollow {
  /** Clears any pending debounce timer. Call from `onDestroy`. */
  cleanup: () => void
}

export function initQuickLookFollow(deps: QuickLookFollowDeps): QuickLookFollow {
  // The generation counter (same pattern as `type-to-jump-state.svelte.ts`)
  // drops out-of-order responses if the user nav-bursts faster than IPC round-trip;
  // each scheduled call captures its generation and bails on a stale fire.
  let quickLookFollowGeneration = 0
  let quickLookFollowTimer: ReturnType<typeof setTimeout> | null = null
  let quickLookLastSentPath: string | undefined

  // Quick Look cursor-follow: while the panel is open, push the path under the
  // focused pane's cursor to the backend on every cursor move, pane switch, or
  // directory navigation. The backend copies a file with no file of its own on this Mac
  // (inside an archive, on a phone or server) out to a temp first, so no skip logic is
  // needed here.
  //
  // Trailing-edge debounce ~100 ms (300 ms for a copy-out): holding ArrowDown
  // shouldn't fire `reloadData` 60×/s, nor pull every file it passes.
  $effect(() => {
    if (!quickLookState.isOpen) {
      // Panel closed → cancel any pending dispatch and forget the last-sent path
      // so re-opening on the same entry doesn't get suppressed by the dedupe.
      if (quickLookFollowTimer !== null) {
        clearTimeout(quickLookFollowTimer)
        quickLookFollowTimer = null
      }
      quickLookLastSentPath = undefined
      return
    }
    const pane = deps.getFocusedPane()
    const paneRef = deps.getPaneRef(pane)
    const path = paneRef?.getPathUnderCursor()
    const volId = deps.getPaneVolumeId(pane)
    // Bail when the pane isn't ready or the cursor isn't on a resolvable entry.
    // No path → don't reloadData with stale state; wait for the next $effect fire
    // once the entry resolves (FilePane fetches it on every cursorIndex change).
    if (!path || !volId) return
    // The row-level answer: a `.zip` or `.docx` row is a real file, so only an entry inside
    // one waits longer, and so does every row on a volume macOS can't open.
    const debounceMs = rowHasFileOnThisMac(volId, path)
      ? QUICK_LOOK_FOLLOW_DEBOUNCE_MS
      : QUICK_LOOK_FOLLOW_COPY_OUT_DEBOUNCE_MS
    const generation = ++quickLookFollowGeneration
    if (quickLookFollowTimer !== null) clearTimeout(quickLookFollowTimer)
    quickLookFollowTimer = setTimeout(() => {
      quickLookFollowTimer = null
      // Stale-generation check: a newer cursor move bumped the generation
      // while this timer was waiting. Drop this fire — the newer one will
      // schedule its own.
      if (generation !== quickLookFollowGeneration) return
      // Panel could have closed during the debounce window. Skip the IPC.
      if (!quickLookState.isOpen) return
      // Skip if the path hasn't actually changed since the last dispatch:
      // a focused-pane setCursorIndex during nav can fire the $effect with
      // the same entry resolved (debounced re-fetch lands later). Cheap to
      // dedupe; backend's `reloadData` is fine but the round-trip isn't free.
      if (path === quickLookLastSentPath) return
      quickLookLastSentPath = path
      quickLookSetPath(path, volId)
        .then((outcome) => {
          // The panel keeps its last preview; the toast says why it didn't move. One toast,
          // replaced in place, however many big entries the cursor passes.
          if (outcome.kind === 'tooLarge' && quickLookState.isOpen)
            showQuickLookTooLarge(outcome.size, outcome.limit, path)
        })
        .catch((e: unknown) => {
          log.warn('quickLookSetPath failed: {error}', { error: e })
        })
    }, debounceMs)
  })

  // Quick Look error-state close: when the focused pane transitions into
  // an error state (volume unmounted, listing failed) while the panel is open,
  // dismiss the panel. Sitting on a stale path while the underlying volume is
  // gone is worse UX than just closing — and the cursor-follow effect above
  // would otherwise be stuck on the last-known path until the user moves
  // focus or navigates somewhere reachable.
  $effect(() => {
    if (!quickLookState.isOpen) return
    const paneRef = deps.getPaneRef(deps.getFocusedPane())
    // `getErrorState` reads two `$state` fields under the hood
    // (`friendlyError`, `unreachable`), so Svelte tracks them through this
    // call and we re-run when either flips. Don't bother destructuring —
    // the call site is the dependency.
    if (paneRef?.getErrorState()) {
      closeFromPaneError()
    }
  })

  return {
    cleanup: () => {
      if (quickLookFollowTimer !== null) clearTimeout(quickLookFollowTimer)
    },
  }
}
