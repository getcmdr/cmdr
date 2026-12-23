/**
 * The transfer dialog's word about extra data the destination can't store (Windows' alternate data
 * streams on a FAT or exFAT stick, #1841), said while the originals are all still there. Asked once
 * the scan preview is done, and again as the typed destination settles; the backend looks through
 * the scanned items only for a drive that can't hold streams.
 *
 * A hint, ❌ never a gate: `null` until an answer for the scan and destination on screen lands, and
 * whenever one doesn't come. Someone who confirms first hears it from the completion toast
 * (`transfer.metadataClass.alternateStreams`). Debounced, latest-wins. Created synchronously in the
 * dialog's init so its `$effect` is tracked.
 */

import { getPlatform } from '#lib/platform/index.js'
import { findStreamLeftBehind } from '#lib/tauri-commands/index.js'

/** Long enough to coalesce typing. */
const DEBOUNCE_MS = 250

/** One answer, with the scan and the destination it answers for. */
interface Answer {
  previewId: string
  volumeId: string
  path: string
  /** The name of one item whose extra data would stay behind. */
  example: string | null
}

export function createTransferLeftBehindStreams(deps: {
  /** The finished scan's id, or `null` while there's nothing to ask about: still scanning, or a
   *  transfer that writes no files of its own (a rename, a compress). */
  getFinishedPreviewId: () => string | null
  getVolumeId: () => string
  getPath: () => string
  getDestroyed: () => boolean
}) {
  let answer = $state.raw<Answer | null>(null)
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
    /** The name of one item whose extra data the destination can't store, or `null`. */
    get example(): string | null {
      return live?.example ?? null
    },
  }
}
