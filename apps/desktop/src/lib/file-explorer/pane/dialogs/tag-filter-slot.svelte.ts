/**
 * The slot of "Filter by tag…": which pane its popover is open on. Its own module, built by
 * `dialog-state.svelte.ts`, like the tag editor's (`tag-editor-slots.svelte.ts`). The picks aren't
 * here: they're the pane's quick filter (`../type-to-jump/pane-tag-filter.svelte.ts`).
 */

import type { PaneTagFilter } from '../type-to-jump/pane-tag-filter.svelte'

/** What the popover opened on. */
export interface TagFilterOpening {
  /** The pane's badge corner. */
  anchor: HTMLElement
  listingId: string
  folderName: string
  filter: PaneTagFilter
}

export function createTagFilterSlot(deps: { onRefocus: () => void }) {
  let opening = $state.raw<TagFilterOpening | null>(null)

  /** Takes it down without a refocus (dismiss-all, MCP close). Whether it was up. */
  function close(): boolean {
    if (!opening) return false
    opening.filter.setPopoverOpen(false)
    opening = null
    return true
  }

  return {
    get opening() {
      return opening
    },
    show: (next: TagFilterOpening): void => {
      close()
      next.filter.setPopoverOpen(true)
      opening = next
    },
    close,
    /** Esc, a click outside, Return on an empty field, or the badge: back to the file list, picks kept. */
    closeAndRefocus: (): void => {
      if (close()) deps.onRefocus()
    },
  }
}
