/**
 * Opening the file a step landed on, in the view the user picked over the last one's own
 * (`viewer-stepping.svelte.ts` decides which step wins).
 */

import type { OpenReason, ViewerContentKind, ViewerOpenResult } from '#lib/ipc/bindings.js'
import { isMediaKind } from './media-view'
import type { RawViewMode } from './raw-byte-view'
import type { PickedMode } from './viewer-view-mode'

/** A file a step opened, with the view to show it in and the media kind a text view hides. */
export interface SteppedOpen {
  result: ViewerOpenResult
  view: RawViewMode | null
  naturalKind: ViewerContentKind | null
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
    return { result, view: picked === 'text' ? null : picked, naturalKind: null }
  }
  try {
    return { result: await request(path, true, 'step'), view: null, naturalKind: result.kind }
  } finally {
    close(result.sessionId)
  }
}
