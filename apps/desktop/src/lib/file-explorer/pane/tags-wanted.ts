/**
 * Whether a pane wants its listing's Finder tags read, and the one place that answers it.
 *
 * The backend sweeps a listing's tags only while its pane wants them (`set_listing_wants`),
 * and the visible-range fast path asks the same question, so no tag I/O happens for a pane
 * that neither shows tags nor sorts or filters by them.
 */

import type { SortColumn } from '../types'

export interface TagsWantedInputs {
  /** The OS has Finder tags at all (`hasCapability('colorTags')`); off macOS nothing reads them. */
  colorTags: boolean
  viewMode: 'full' | 'brief'
  /** The Full view's Tags column is on. Brief has no such column, so it never counts there. */
  tagsColumnShown: boolean
  /** `listing.showTags`: Name's dots in either view (while the Tags column shows, the column carries them). */
  showTagsSetting: boolean
  sortBy: SortColumn
  /** The quick filter has a `tag:` in it, or "Filter by tag…" is open (`type-to-jump/pane-tag-filter.svelte.ts`). */
  filtersByTag: boolean
}

/** The pane shows tags (column or dots), or orders or filters its rows by them. */
export function paneWantsTags(inputs: TagsWantedInputs): boolean {
  if (!inputs.colorTags) return false
  if (inputs.sortBy === 'tags' || inputs.filtersByTag) return true
  if (inputs.viewMode === 'full' && inputs.tagsColumnShown) return true
  return inputs.showTagsSetting
}
