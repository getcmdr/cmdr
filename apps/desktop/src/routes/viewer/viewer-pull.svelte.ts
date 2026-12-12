/**
 * What the viewer shows while an open pulls its file into a preview temp first (a file
 * on a phone or server, a big entry in a zip), or while a picture or PDF on a volume
 * makes its way to the webview. The backend emits `viewer-pull-progress` or
 * `viewer-media-load` to this window as it reads; this decides when that's worth showing,
 * and what the bar draws.
 *
 * - Hidden for the first second, so a quick pull never flashes a bar.
 * - Hidden while nothing is being pulled: an ordinary open that's merely slow keeps the
 *   plain loading line, since it has no honest progress to show.
 * - `stalled` once no new bytes arrive for a few seconds, which stops the bar's
 *   shimmer. Giving up is the backend's call (its stall rule answers
 *   `stoppedResponding`); this only stops claiming motion that isn't happening.
 * - A cloud-only file (`viewer-cloud-download`) shows too, with no bytes: its provider
 *   downloads it and reports nothing Cmdr can count, so the panel names the provider
 *   over a spinner instead of a bar (getcmdr/cmdr#1934).
 */

import type { ViewerMediaLoad } from '#lib/ipc/bindings.js'

/** How long an open pulls before the bar appears. */
export const PULL_BAR_DELAY_MS = 1000
/** How long without new bytes before the bar reads as halted. */
export const PULL_STALLED_AFTER_MS = 3000
/** How often `stalled` re-checks the clock while an open pulls. */
const CLOCK_TICK_MS = 500

/** A cloud provider downloading the file, shaped like the backend's `ViewerCloudDownload`. */
export interface CloudWait {
  /** The provider's own name ("OneDrive"), or `null` when Cmdr doesn't know who holds it. */
  provider: string | null
}

/** One progress report, shaped like the backend's `ViewerPullProgress`. */
export interface PullReport {
  bytesDone: number
  /** `null` when the source didn't say how big the file is. */
  bytesTotal: number | null
}

export function createViewerPull() {
  let active = $state(false)
  let delayPassed = $state(false)
  let progress = $state<PullReport | null>(null)
  /** Set while a cloud provider downloads the file: who holds it, `null` when unknown. */
  let cloud = $state<CloudWait | null>(null)
  let lastNewsAt = $state(0)
  let clock = $state(0)
  let delayTimer: ReturnType<typeof setTimeout> | undefined
  let clockTimer: ReturnType<typeof setInterval> | undefined

  function stopTimers(): void {
    clearTimeout(delayTimer)
    clearInterval(clockTimer)
    delayTimer = undefined
    clockTimer = undefined
  }

  return {
    /** An open starts: forget the last one and start the one-second delay. */
    start(): void {
      stopTimers()
      active = true
      delayPassed = false
      progress = null
      cloud = null
      lastNewsAt = Date.now()
      clock = lastNewsAt
      delayTimer = setTimeout(() => {
        delayPassed = true
      }, PULL_BAR_DELAY_MS)
      clockTimer = setInterval(() => {
        clock = Date.now()
      }, CLOCK_TICK_MS)
    },

    /** The backend reported progress. Ignored between opens. */
    report(next: PullReport): void {
      if (!active) return
      if (progress?.bytesDone !== next.bytesDone) {
        lastNewsAt = Date.now()
        clock = lastNewsAt
      }
      progress = next
    },

    /** The backend said the file is only in the cloud, so its provider downloads it first. */
    cloudDownload(next: CloudWait): void {
      if (!active) return
      cloud = next
    },

    /** The open resolved, one way or the other. */
    finish(): void {
      stopTimers()
      active = false
      delayPassed = false
      progress = null
      cloud = null
    },

    destroy(): void {
      stopTimers()
    },

    /** Started and not yet finished, whether or not the bar shows. */
    get active(): boolean {
      return active
    },

    get visible(): boolean {
      return active && delayPassed && (progress !== null || cloud !== null)
    },

    /** Who's downloading the file while the open waits on a cloud provider, else `null`. */
    get cloud(): CloudWait | null {
      return cloud
    },

    get bytesDone(): number {
      return progress?.bytesDone ?? 0
    },

    get bytesTotal(): number | null {
      return progress?.bytesTotal ?? null
    },

    /** How far along, 0–1, or `null` when the total is unknown (or zero). */
    get fraction(): number | null {
      const total = progress?.bytesTotal ?? null
      if (progress === null || total === null || total === 0) return null
      return Math.min(1, progress.bytesDone / total)
    },

    get stalled(): boolean {
      return active && clock - lastNewsAt >= PULL_STALLED_AFTER_MS
    },
  }
}

/**
 * Applies one `viewer-media-load` report to the pull that follows `token`'s request.
 * News of another token (a session this window already left) changes nothing. Answers
 * `true` when the volume stopped delivering, so the page can say why (`load.failure`, through
 * `handleMediaLoadFailure`): an `<img>` can only call that a damaged file, and an `<embed>`
 * says nothing at all.
 */
export function followMediaLoad(
  pull: ReturnType<typeof createViewerPull>,
  token: string | null,
  load: ViewerMediaLoad,
): boolean {
  if (load.token !== token) return false
  if (load.stage === 'reading') {
    pull.report({ bytesDone: load.bytesDone, bytesTotal: load.bytesTotal })
    return false
  }
  pull.finish()
  return load.stage === 'failed'
}
