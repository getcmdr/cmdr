/**
 * The pane's half of N and P in the viewer: when a viewer window goes on to another file of a
 * listing, the pane showing that listing moves its cursor there.
 */

import type { PaneAccess } from '../pane-access'
import type { FilePaneAPI } from '../types'

type MoveCursor = (pane: FilePaneAPI, name: string, guard: { isWanted: () => boolean }) => Promise<unknown>

/**
 * Neither pane takes focus, no selection changes, and with the listing in no pane nothing
 * happens. A file that just went leaves the cursor alone.
 */
export function createViewerStepFollower(access: PaneAccess, moveCursor: MoveCursor) {
  /** Counts the steps, so a slow answer never pulls the cursor back from a newer one. */
  let latest = 0

  return async function followViewerStep({ listingId, name }: { listingId: string; name: string }): Promise<void> {
    const step = ++latest
    const pane = (['left', 'right'] as const)
      .map((side) => access.getPaneRef(side))
      .find((ref) => ref?.getListingId() === listingId)
    if (pane) await moveCursor(pane, name, { isWanted: () => step === latest })
  }
}
