/**
 * Opens "Filter by tag…" on a pane, or closes it where it's already open (the badge is a toggle).
 * Only where the pane's rows can hold Finder tags; elsewhere it does nothing, as the greyed menu
 * row says. A running jump ends first: its badge would sit between the popover and the filter's.
 */

import type { createDialogState } from '../pane/dialogs/dialog-state.svelte'
import type { PaneAccess } from '../pane/pane-access'

type DialogState = Pick<
  ReturnType<typeof createDialogState>,
  'tagFilterProps' | 'showTagFilter' | 'handleTagFilterClose'
>

export function toggleTagFilter(
  access: Pick<PaneAccess, 'getPaneRef'>,
  dialogs: DialogState,
  side: 'left' | 'right',
): void {
  const paneRef = access.getPaneRef(side)
  const opening = paneRef?.getTagFilterOpening()
  if (!paneRef || !opening) return
  if (dialogs.tagFilterProps?.filter === opening.filter) {
    dialogs.handleTagFilterClose()
    return
  }
  paneRef.endJump()
  dialogs.showTagFilter(opening)
}
