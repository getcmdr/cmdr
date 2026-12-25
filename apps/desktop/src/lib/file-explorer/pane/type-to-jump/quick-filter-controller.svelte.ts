/**
 * Quick filter for a file pane: Total Commander's "type to narrow the list".
 * One instance per pane, inside `FilePane`, alongside the type-to-jump
 * controller; which of the two a keystroke reaches is the
 * `fileExplorer.typeToJump.mode` setting (`routeTypingKey` in
 * `type-to-jump-keys.ts`).
 *
 * The filtering itself is the backend's: the filter lives on the listing and is
 * an input to its ONE row-visibility predicate
 * (`crates/cmdr-listing/src/row_filter.rs`), so counts, ranges,
 * selection indices, and `directory-diff` rows all speak the filtered row space.
 * This controller only holds the pattern, ships what it asks for, and applies the answer
 * (count, cursor, selection) to the pane.
 *
 * ## One pattern, names and tags
 *
 * `pattern` is the ONLY state of the filter: `tag:red report` filters by a Finder tag and a name
 * (`tag-filter-grammar.ts`), the "Filter by tag…" popover rewrites its tags through `pick`, and
 * the badge, the MCP mirror, and the announcer read it. ❌ No second store of picked tags. A
 * pattern naming a tag waits until every row's tags are read before it goes out
 * (`listing-tags.svelte.ts`); where tags can't be stored, `tag:` is plain text.
 *
 * ## One request in flight, latest pattern wins
 *
 * Each IPC call swaps the listing's row space, so two in flight could land in
 * either order and leave the pane drawing one pattern's rows under another's
 * indicator. So calls run one at a time, and each sends the pattern as it stands
 * when it STARTS: a successful burst costs at most one extra round trip.
 *
 * ## Typing stops at the last match
 *
 * A pattern that GROWS is sent with `refuseEmpty`: when it would match nothing,
 * the backend keeps the old filter and says so (`accepted: false`), and the
 * controller replays refused growth one character at a time, dropping only
 * characters that match nothing (Total Commander's rule). Successful bursts
 * stay batched. A shrinking pattern (Backspace) is never refused: it can't match
 * less than the longer one did. Clear, Backspace, and reset cancel replay so
 * their newer pattern stands; newly appended characters follow the replay. A tag picked
 * in the popover is never refused either: it may empty the pane, which then says why.
 *
 * ## The new row space starts at a diff sequence
 *
 * A change of filter answers the `directory-diff` sequence its rows start at
 * (`sequence`). The pane takes it as its last applied one, so a diff the
 * backend numbered before the switch, which speaks the old rows, is skipped; the
 * full refetch the switch triggers already holds its change.
 *
 * A pattern belongs to its listing. A new listing (navigation, tab switch)
 * starts unfiltered on the backend, so `reset()` drops the pattern without IPC,
 * and an answer for a listing the pane has left is dropped.
 */

import { setListingNameFilter } from '#lib/tauri-commands/index.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { NameFilterResult, PaneFilter } from '#lib/ipc/bindings.js'
import { tagKey } from '../../tags/tag-key'
import type { ListingUpdateQueue } from '../listing/listing-update-queue'
import type { PaneRowState } from '../listing/pane-row-state'
import { parseFilter, splitTagsAndName, toPaneFilter } from './tag-filter-grammar'

const log = getAppLogger('fileExplorer')

/** What the pane needs to apply after a filter change, in FRONTEND indices (`..` included). */
export interface QuickFilterApplied {
  totalCount: number
  /** Hidden items matching the filter that an empty pane hides (its empty state's hint). */
  hiddenCount: number
  cursorIndex: number
  selectedIndices: number[]
  /** The diff sequence the new row space starts at; `null` when the row space didn't change. */
  sequence: number | null
}

export interface QuickFilterControllerDeps {
  rowState?: PaneRowState
  runListingUpdate: ListingUpdateQueue
  getListingId: () => string
  getLoading: () => boolean
  /** Whether the pane's volume kind has a real backend listing to filter. */
  getHasBackendListing: () => boolean
  getIncludeHidden: () => boolean
  getHasParent: () => boolean
  /** The file under the cursor (never `..`), to keep the cursor on it. */
  getCursorFilename: () => string | undefined
  /** Selected rows, FRONTEND indices. */
  getSelectedIndices: () => number[]
  /** Filtering by tag; absent where the pane never offers it (tests). */
  tags?: {
    /** Whether the pane's rows can hold Finder tags, so `tag:` means something. */
    canFilterByTag: () => boolean
    /** Resolves `true` once every row's tags are read, `false` when Esc ended the wait (`onCancel` ran). */
    ready: (onCancel: () => void) => Promise<boolean>
  }
  /** Apply the new row space: count, cursor, selection, and a full refetch of the rows. */
  apply: (applied: QuickFilterApplied) => void
}

export interface QuickFilterController {
  /** The pattern the user has typed; empty when no filter is on. */
  readonly pattern: string
  /** The keys (`tagKey`) of the tags the rows are filtered by now, ones no row has left out. */
  readonly filteringTagKeys: readonly string[]
  /** The rows are the ones the pattern asks for: no change to it is on its way. */
  readonly isSettled: boolean
  /** A name or a tag narrows the rows now. A tag still being typed doesn't, nor a name nothing matched. */
  readonly isNarrowing: boolean
  /** No name matched the pattern's last word, which may be `tag:` being typed, so it filters nothing. */
  readonly usedFallback: boolean
  /** Whether a quote is open after `tag:`, so Space types a space. */
  isQuoteOpen: () => boolean
  /** The pattern's tag words and its name apart; all of it is the name where tags can't be stored. */
  split: () => { tags: string; name: string }
  isActive: () => boolean
  /** Whether the pane has a listing to filter right now. */
  canFilter: () => boolean
  append: (char: string) => void
  /** Puts a whole pattern on, the way ⌃S brings it back from Jump. No-op without a listing to filter. */
  replace: (next: string) => void
  /** Puts a pattern the popover wrote on, even one that leaves no rows. */
  pick: (next: string) => void
  backspace: () => void
  /** Clears the pattern and shows every row again. */
  clear: () => void
  /** Forgets the pattern without IPC: the pane moved to a listing that starts unfiltered. */
  reset: () => void
}

/** Backend row indices from frontend ones: drops `..` and shifts the rest. */
function toBackend(indices: number[], hasParent: boolean): number[] {
  if (!hasParent) return indices
  return indices.filter((i) => i > 0).map((i) => i - 1)
}

export function createQuickFilterController(deps: QuickFilterControllerDeps): QuickFilterController {
  let pattern = $state('')
  /** The pattern the backend's listing holds, per our last answered call. */
  let applied = $state('')
  /** What the last accepted answer said about it. */
  let filteringTagKeys = $state.raw<readonly string[]>([])
  let isNarrowing = $state<boolean>(false)
  let fellBackOn = $state<string | null>(null)
  /** A pattern the popover wrote, to send as it is before anything typed since. */
  let picked: string | null = null
  let inFlight = false
  // Destructive edits invalidate a replay; appending can keep its untested suffix.
  let edit = 0
  let generation = 0

  function canFilter(): boolean {
    return deps.getListingId() !== '' && !deps.getLoading() && deps.getHasBackendListing()
  }

  /** What the backend says about an accepted pattern, for the badge. */
  function noteAnswer(sent: string, asked: PaneFilter, result: NameFilterResult): void {
    applied = sent
    const unknown = result.unknownTags.map(tagKey)
    filteringTagKeys = asked.tags.map(tagKey).filter((key) => !unknown.includes(key))
    fellBackOn = result.usedFallback ? sent : null
    const name = result.usedFallback ? asked.nameFallback : asked.name
    isNarrowing = !!name || filteringTagKeys.length > 0
  }

  /** `undefined` when nothing came of it: the pane moved on, or Esc ended the wait for tags. */
  async function sendOnce(listingId: string, sent: string, isPick = false): Promise<boolean | undefined> {
    const startedGeneration = generation
    const asked = toPaneFilter(sent, deps.tags?.canFilterByTag() ?? false)
    // Outside `changeView`: a view change waits for the ones before it, and this can take a while.
    if (asked.tags.length > 0 && deps.tags && !(await deps.tags.ready(clear))) return undefined
    if (deps.getListingId() !== listingId || generation !== startedGeneration) return undefined
    const refuseEmpty = !isPick && sent.length > applied.length
    if (deps.rowState) {
      let answer: NameFilterResult | undefined
      const hasParent = deps.getHasParent()
      await deps.rowState.changeView({
        isCurrent: () => deps.getListingId() === listingId && generation === startedGeneration,
        request: async (token) => {
          const result = await setListingNameFilter(
            listingId,
            asked,
            token.includeHidden,
            deps.getCursorFilename(),
            toBackend(deps.getSelectedIndices(), hasParent),
            refuseEmpty,
            token.sequence,
          )
          answer = result
          return { ...result, sequence: result.sequence ?? token.sequence }
        },
        install: (result) => {
          if (!answer?.accepted) return
          noteAnswer(sent, asked, answer)
          const offset = hasParent ? 1 : 0
          deps.apply({
            totalCount: result.totalCount,
            hiddenCount: result.hiddenCount,
            cursorIndex:
              result.newCursorIndex === null ? (result.totalCount > 0 ? offset : 0) : result.newCursorIndex + offset,
            selectedIndices: result.newSelectedIndices.map((i) => i + offset),
            sequence: result.sequence,
          })
        },
      })
      return answer?.accepted
    }
    return deps.runListingUpdate(async () => {
      if (deps.getListingId() !== listingId || generation !== startedGeneration) return
      const hasParent = deps.getHasParent()
      const result = await setListingNameFilter(
        listingId,
        asked,
        deps.getIncludeHidden(),
        deps.getCursorFilename(),
        toBackend(deps.getSelectedIndices(), hasParent),
        refuseEmpty,
      )
      // The pane moved on while we waited: this answer describes rows it no longer shows.
      if (deps.getListingId() !== listingId || generation !== startedGeneration) return
      if (!result.accepted) return false
      noteAnswer(sent, asked, result)
      const offset = hasParent ? 1 : 0
      const firstRow = result.totalCount > 0 ? offset : 0
      deps.apply({
        totalCount: result.totalCount,
        hiddenCount: result.hiddenCount,
        cursorIndex: result.newCursorIndex === null ? firstRow : result.newCursorIndex + offset,
        selectedIndices: result.newSelectedIndices.map((i) => i + offset),
        sequence: result.sequence,
      })
      return true
    })
  }

  async function sendPattern(listingId: string): Promise<void> {
    const sent = pattern
    const base = applied
    const startedEdit = edit
    const accepted = await sendOnce(listingId, sent)
    if (accepted !== false || edit !== startedEdit) return
    if (!sent.startsWith(base)) {
      if (pattern.startsWith(sent)) pattern = applied
      return
    }
    const suffix = Array.from(sent.slice(base.length))
    for (const char of suffix) {
      const candidate = applied + char
      // A single-character refusal already tells us everything; don't retry it.
      const matches = suffix.length === 1 ? false : await sendOnce(listingId, candidate)
      if (matches === undefined || edit !== startedEdit) return
      if (!matches) pattern = applied + pattern.slice(candidate.length)
    }
  }

  async function sync(): Promise<void> {
    if (inFlight) return
    inFlight = true
    const startedGeneration = generation
    try {
      // Re-check after each call: keystrokes that landed meanwhile only moved `pattern`.
      while (pattern !== applied || picked !== null) {
        const listingId = deps.getListingId()
        if (listingId === '') return
        if (picked === null) {
          await sendPattern(listingId)
        } else {
          const sent = picked
          picked = null
          await sendOnce(listingId, sent, true)
        }
        if (deps.getListingId() !== listingId) return
      }
    } catch (e) {
      // The backend refusal is typed (`ListingLookupError`); a gone listing is the
      // ordinary race with a navigation, and the next listing starts unfiltered.
      log.warn("quick filter couldn't apply: {reason}", { reason: (e as { type?: string }).type ?? e })
    } finally {
      inFlight = false
      // New-listing typing may have queued behind a departed listing's call.
      if (generation !== startedGeneration && pattern !== applied) void sync()
    }
  }

  function setPattern(next: string): void {
    pattern = next
    void sync()
  }

  function clear(): void {
    if (pattern === '') return
    edit++
    picked = null
    setPattern('')
  }

  return {
    get pattern() {
      return pattern
    },
    get filteringTagKeys() {
      return filteringTagKeys
    },
    get isSettled() {
      return pattern === applied
    },
    get isNarrowing() {
      return isNarrowing
    },
    get usedFallback() {
      return fellBackOn !== null && fellBackOn === pattern
    },
    isQuoteOpen: () => (deps.tags?.canFilterByTag() ?? false) && parseFilter(pattern).isQuoteOpen,
    split: () => (deps.tags?.canFilterByTag() ? splitTagsAndName(pattern) : { tags: '', name: pattern }),
    isActive: () => pattern !== '',
    canFilter,
    replace: (next: string) => {
      if (!canFilter()) return
      edit++
      setPattern(next)
    },
    append: (char: string) => {
      if (!canFilter()) return
      setPattern(pattern + char)
    },
    backspace: () => {
      if (pattern === '') return
      edit++
      setPattern(Array.from(pattern).slice(0, -1).join(''))
    },
    clear,
    pick: (next: string) => {
      if (!canFilter()) return
      edit++
      picked = next
      setPattern(next)
    },
    reset: () => {
      edit++
      generation++
      pattern = ''
      applied = ''
      picked = null
      filteringTagKeys = []
      fellBackOn = null
      isNarrowing = false
    },
  }
}
