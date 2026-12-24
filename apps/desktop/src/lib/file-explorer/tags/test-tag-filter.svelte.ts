/** A stand-in for a pane's tag filter whose rows and picks a test moves, reactive like the real one. */

import { tagFilterRows, type TagFilterRow } from './tag-filter-model'
import { tagKey } from './tag-key'

const COLORS: Record<string, number> = { Red: 6, Blue: 4 }

export function createReactiveTagFilter(initial: string[] | null, initiallyPicked: string[] = []) {
  let names = $state.raw(initial)
  let picked = $state.raw(initiallyPicked)
  let listing = $state('listing-1')
  let isPopoverOpen = $state(false)
  const toggled: string[] = []
  let cleared = 0

  return {
    get rows(): TagFilterRow[] | null {
      return (
        names &&
        tagFilterRows(
          names.map((name) => ({ name, color: COLORS[name] ?? 0, count: 1 })),
          [],
          picked.map(tagKey),
        )
      )
    },
    toggle(row: TagFilterRow) {
      toggled.push(row.name)
      picked = row.isPicked ? picked.filter((name) => name !== row.name) : [...picked, row.name]
    },
    clearPicks() {
      cleared += 1
      picked = []
    },
    get isPopoverOpen() {
      return isPopoverOpen
    },
    setPopoverOpen(open: boolean) {
      isPopoverOpen = open
    },
    isOpenOn: (id: string) => listing === id,
    toggled,
    get cleared() {
      return cleared
    },
    setNames(next: string[] | null) {
      names = next
    },
    setPicked(next: string[]) {
      picked = next
    },
    setListing(next: string) {
      listing = next
    },
  }
}
