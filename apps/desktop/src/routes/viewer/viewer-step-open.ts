/**
 * Opening the file a step landed on, in the view the user picked over the last one's own
 * (`viewer-stepping.svelte.ts` decides which step wins).
 */

import type { OpenReason, ViewerContentKind, ViewerOpenResult } from '#lib/ipc/bindings.js'
import { isMediaKind, mediaUrl } from './media-view'
import type { RawViewMode } from './raw-byte-view'
import type { PickedMode } from './viewer-view-mode'

/** A file a step opened, with the view to show it in and the media kind a text view hides. */
export interface SteppedOpen {
  result: ViewerOpenResult
  view: RawViewMode | null
  naturalKind: ViewerContentKind | null
  /** The picture, loaded ahead. ❗ Held until the page draws its own, or WebKit may drop the decode. */
  picture?: HTMLImageElement
}

/**
 * How long the last picture stays up while the next one loads. A big photo takes some 50 ms; past
 * this the page goes on without it and shows its own loading state.
 */
const PICTURE_WAIT_MS = 250

/**
 * Loads a picture before the window goes on to it, so stepping never flashes the empty backdrop
 * between two pictures. One that breaks or takes too long is the view's to show.
 */
async function loadAhead(token: string): Promise<HTMLImageElement> {
  const picture = new Image()
  picture.src = mediaUrl(token)
  let timer: ReturnType<typeof setTimeout> | undefined
  await Promise.race([
    picture.decode().catch(() => {}),
    new Promise<void>((resolve) => {
      timer = setTimeout(resolve, PICTURE_WAIT_MS)
    }),
  ])
  clearTimeout(timer)
  return picture
}

interface SteppedOpenDeps {
  picked: PickedMode | null
  request: (path: string, asText: boolean, reason: OpenReason) => Promise<ViewerOpenResult>
  /** How many opens this window has asked for, which says whether a newer one overtook this. */
  opens: () => number
  close: (sessionId: string) => void
}

/**
 * Opens `path` for a step. ❗ A picture picked as text opens its natural way first: only that says
 * it is a picture, which is what lets the toolbar offer it as one again, and a text file has
 * nothing to reopen.
 */
export async function openStepped(
  path: string,
  { picked, request, opens, close }: SteppedOpenDeps,
): Promise<SteppedOpen> {
  const opening = request(path, false, 'step')
  const turn = opens()
  const result = await opening
  // Overtaken by a newer step: a second open for this file would abandon that one's.
  if (picked !== 'text' || turn !== opens() || !isMediaKind(result.kind)) {
    const view = picked === 'text' ? null : picked
    // Nothing to load ahead: an overtaken file never shows, Hex and Binary draw no picture, and one
    // still coming off a volume has its own progress to show.
    const isDrawn = turn === opens() && view === null && result.kind === 'image' && !result.mediaFromVolume
    if (!isDrawn || result.mediaToken === null) return { result, view, naturalKind: null }
    return { result, view, naturalKind: null, picture: await loadAhead(result.mediaToken) }
  }
  try {
    return { result: await request(path, true, 'step'), view: null, naturalKind: result.kind }
  } finally {
    close(result.sessionId)
  }
}
