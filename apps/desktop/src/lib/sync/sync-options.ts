/**
 * The dialog's knobs at rest: the defaults, Compare by's order, and the last settings
 * (`sync-last.json`) a dialog opens with and closes into. `sync-state.svelte.ts` decides when;
 * this holds what. The rules: `DETAILS.md` § "Last settings".
 */

import {
  getSyncLastSettings,
  saveSyncLastSettings,
  type CompareBy,
  type CompareOptions,
  type SyncLastSettings,
  type SyncShowFilters,
} from '#lib/tauri-commands/sync.js'
import { getAppLogger } from '#lib/logging/logger.js'
import type { SyncDialogRequest } from './sync-trigger.svelte'

const log = getAppLogger('sync')

/** The options a fresh dialog starts with, beside what the request and the panes say. */
export const DEFAULT_OPTIONS: Required<CompareOptions> = {
  by: 'dateAndSize',
  toleranceSecs: 2,
  ignoreHourShift: false,
  timeOffsetSecs: 0,
  subfolders: true,
  includeHidden: false,
  filter: { include: [], exclude: [] },
}

/** Compare by's choices, in the dropdown's order, which ⌘B steps through. */
export const COMPARE_BY_ORDER: readonly CompareBy[] = ['dateAndSize', 'sizeOnly', 'content']

/** The choice after `by` in the dropdown, wrapping from the last back to the first. */
export function nextCompareBy(by: CompareBy): CompareBy {
  return COMPARE_BY_ORDER[(COMPARE_BY_ORDER.indexOf(by) + 1) % COMPARE_BY_ORDER.length]
}

/** Everything shows, as Total Commander opens. */
export const ALL_FILTERS: SyncShowFilters = {
  leftToRight: true,
  equal: true,
  differs: true,
  rightToLeft: true,
  duplicates: true,
  singles: true,
}

/**
 * The options a dialog opens with: the defaults, the pane's hidden files, the remembered ones, then
 * what the request named. A request's filter replaces the remembered one whole.
 */
export function openingOptions(
  request: SyncDialogRequest,
  includeHiddenDefault: boolean,
  last: SyncLastSettings | null,
): Required<CompareOptions> {
  const remembered = last?.options ?? {}
  const filter = request.options?.filter ?? remembered.filter
  return {
    ...DEFAULT_OPTIONS,
    includeHidden: includeHiddenDefault,
    ...remembered,
    ...request.options,
    filter: { ...DEFAULT_OPTIONS.filter, ...filter },
  }
}

/** The last settings, or `null` when none are kept or they can't be read (the dialog then opens with the defaults). */
export async function readLastSettings(): Promise<SyncLastSettings | null> {
  try {
    return await getSyncLastSettings()
  } catch (error: unknown) {
    log.warn("Couldn't read the last sync settings: {error}", { error })
    return null
  }
}

/** Keeps `settings` for the next ⌥⇧F5, in the background. */
export function rememberSettings(settings: SyncLastSettings): void {
  saveSyncLastSettings(settings).catch((error: unknown) => {
    log.warn("Couldn't remember the sync settings: {error}", { error })
  })
}

export function sameFilters(a: SyncShowFilters, b: SyncShowFilters): boolean {
  return (Object.keys(a) as (keyof SyncShowFilters)[]).every((key) => a[key] === b[key])
}
