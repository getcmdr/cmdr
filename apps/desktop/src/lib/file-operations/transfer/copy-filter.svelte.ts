/**
 * The copy dialog's "Only some files": which files go along, by name, in Synchronize folders' syntax
 * (`#lib/utils/name-filter.ts`).
 *
 * Held by `TransferDialog` ONLY, and never remembered: a filter that lingers from an earlier copy
 * would leave files out unnoticed. It applies to a plain copy alone (`getApplies`); the text stays
 * while another mode is up, so switching back to Copy brings it back.
 *
 * Two readings of the text: `latest` is what the field says right now, which a confirm sends and the
 * conflict check goes by; `applied` follows once the typing rests, which is what the scan walks for.
 */

import { parseNameFilter, sameNameFilter } from '#lib/utils/name-filter.js'
import type { NameFilter } from '#lib/tauri-commands/index.js'
import type { createTransferScanState } from './transfer-scan-state.svelte'

/** How long the field rests before the source is walked again: Synchronize folders' own beat. */
export const COPY_FILTER_DEBOUNCE_MS = 300

/** The text's filter, or `null` when it filters nothing (empty, or only separators). */
function filterOf(text: string): NameFilter | null {
  const filter = parseNameFilter(text)
  return (filter.include?.length ?? 0) + (filter.exclude?.length ?? 0) > 0 ? filter : null
}

export function createCopyFilter({ getApplies }: { getApplies: () => boolean }) {
  let text = $state('')
  let settledText = $state('')
  let expanded = $state(false)
  let timer: ReturnType<typeof setTimeout> | undefined

  const applies = $derived(getApplies())
  const latest = $derived(applies ? filterOf(text) : null)
  const applied = $derived(applies ? filterOf(settledText) : null)

  /** Applies what's typed at once: a confirm mustn't wait for the typing to rest. */
  function settle(): void {
    clearTimeout(timer)
    settledText = text
  }

  return {
    settle,
    /** Drops a pending rest: the dialog is closing. */
    cancel(): void {
      clearTimeout(timer)
    },
    toggle(): void {
      expanded = !expanded
    },
    get text() {
      return text
    },
    set text(next: string) {
      text = next
      clearTimeout(timer)
      timer = setTimeout(settle, COPY_FILTER_DEBOUNCE_MS)
    },
    get expanded() {
      return expanded
    },
    /** Whether the row shows, and the filter counts: a plain copy that doesn't go into a zip. */
    get applies() {
      return applies
    },
    get latest() {
      return latest
    },
    get applied() {
      return applied
    },
  }
}

/** Whether `filter` leaves out every file. Only a finished walk with that very filter can tell. */
export function leavesOutEveryFile(
  filter: NameFilter | null,
  scan: Pick<
    ReturnType<typeof createTransferScanState>,
    'walkedOnlyFiles' | 'scanComplete' | 'filesFound' | 'leftOutByFilter'
  >,
): boolean {
  return (
    filter !== null &&
    sameNameFilter(filter, scan.walkedOnlyFiles ?? undefined) &&
    scan.scanComplete &&
    scan.filesFound === 0 &&
    scan.leftOutByFilter > 0
  )
}

export type CopyFilter = ReturnType<typeof createCopyFilter>
