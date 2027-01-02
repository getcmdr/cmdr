import type { ColumnListCursorKeyOptions } from '#lib/ui/column-list-types.js'

/** Shape of the `bind:this` ref for `QueryResults.svelte`: what the dialog calls. */
export interface QueryResultsAPI {
  scrollCursorIntoView(): void
  cursorTarget(event: KeyboardEvent, from: number, options?: ColumnListCursorKeyOptions): number | null
  // The query field is a combobox over the result list: focus stays in the field while
  // ↑/↓ move the cursor, so the cursor row reaches a screen reader only as its
  // `aria-activedescendant`. All three read through `QueryResults`, which owns the list.
  readonly listboxId: string
  isListShown(): boolean
  cursorOptionId(): string | undefined
}
