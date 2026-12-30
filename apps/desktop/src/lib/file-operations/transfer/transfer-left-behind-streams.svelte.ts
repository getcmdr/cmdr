/**
 * The transfer dialog's word about extra data that won't go along (Windows' alternate data streams, on
 * their way to a FAT or exFAT stick, #1841, or to a server, a phone, or a bucket, #2321), said while the
 * originals are all still there. Asked once the scan preview is done, and again as the typed destination
 * settles; the backend looks through the scanned items only for a destination that won't get them.
 *
 * A hint, ❌ never a gate: `null` until an answer for the scan and destination on screen lands, and
 * whenever one doesn't come. Someone who confirms a copy first hears it from the completion toast
 * (`transfer.streamsNotCopied`), and a move confirmed without the line keeps every
 * original that would lose something (`warnedOfLostStreams`, #2325). Debounced, latest-wins. Created
 * synchronously in the dialog's init so its `$effect` is tracked.
 */

import { getPlatform } from '#lib/platform/index.js'
import { findStreamLeftBehind } from '#lib/tauri-commands/index.js'

/** Long enough to coalesce typing. */
const DEBOUNCE_MS = 250

/** How long the line has to be on screen before a confirm counts as made with it in view. Longer
 *  than an Enter that was already on its way takes to arrive, and long enough to notice a new line
 *  in the dialog. Too short to have noticed it costs nothing: the original stays. */
export const TIME_TO_NOTICE_MS = 1000

/** One answer, with the scan and the destination it answers for. */
export interface LeftBehindStreamsAnswer {
  previewId: string
  volumeId: string
  path: string
  /** The name of one item whose extra data would stay behind. */
  example: string | null
}

function hasExample(answer: LeftBehindStreamsAnswer | null): answer is LeftBehindStreamsAnswer & { example: string } {
  return answer !== null && answer.example !== null
}

export function createTransferLeftBehindStreams(deps: {
  /** The finished scan's id, or `null` while there's nothing to ask about: still scanning, or a
   *  transfer that writes no files of its own (a rename, a compress). */
  getFinishedPreviewId: () => string | null
  getVolumeId: () => string
  getPath: () => string
  getDestroyed: () => boolean
}) {
  let answer = $state.raw<LeftBehindStreamsAnswer | null>(null)
  let asked = 0
  const live = $derived(
    answer !== null &&
      answer.previewId === deps.getFinishedPreviewId() &&
      answer.volumeId === deps.getVolumeId() &&
      answer.path === deps.getPath()
      ? answer
      : null,
  )

  $effect(() => {
    const previewId = deps.getFinishedPreviewId()
    const volumeId = deps.getVolumeId()
    const path = deps.getPath()
    const ask = ++asked
    // Only Windows' own filesystems hold such data, so nothing is worth asking elsewhere.
    if (getPlatform() !== 'windows' || previewId === null || path.trim() === '') return
    const timer = setTimeout(() => {
      findStreamLeftBehind(previewId, volumeId, path).then(
        (example) => {
          if (ask !== asked || deps.getDestroyed()) return
          answer = { previewId, volumeId, path, example }
        },
        () => {},
      )
    }, DEBOUNCE_MS)
    return () => {
      clearTimeout(timer)
    }
  })

  return {
    /** What to warn about, or `null` for nothing. The same object for as long as it's the same
     *  warning, so whoever saw it can tell that it still holds. */
    get warning(): (LeftBehindStreamsAnswer & { example: string }) | null {
      return hasExample(live) ? live : null
    },
  }
}

/**
 * The line a person had the time to notice: the one `getShown` answers, once it has been on screen
 * for `TIME_TO_NOTICE_MS` without a break. `getShown` is the line as the dialog draws it, `null`
 * for none. Its effect runs once the DOM has the line. Created synchronously in the dialog's init.
 */
export function createNoticedLine<Line extends object>(getShown: () => Line | null) {
  let noticed: Line | null = null
  $effect(() => {
    const shown = getShown()
    if (shown === null) return
    const timer = setTimeout(() => {
      noticed = shown
    }, TIME_TO_NOTICE_MS)
    return () => {
      clearTimeout(timer)
      noticed = null
    }
  })
  return {
    get current(): Line | null {
      return noticed
    },
  }
}
