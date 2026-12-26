/**
 * Which of the picked rows Extract (⌥F9) takes: the one rule behind the transfer dialog's Extract
 * mode, its "skipped" count, the "nothing here is an archive" toast, and the right-click row, so
 * they can't disagree.
 *
 * By name, like Enter (`archive-enter-policy.ts`): the backend reads the bytes when it opens one.
 */
import { isArchiveContinuationName } from '../volume/archive-paths'
import { isConfirmedSfxArchive } from '../volume/confirmed-sfx-archives.svelte'
import { enterFormatOf, type EnterCandidate } from './archive-enter-policy'

/** A picked row, as much of it as the rule reads. */
export interface ExtractCandidate extends EnterCandidate {
  path: string
}

export interface ExtractSelection<T extends ExtractCandidate> {
  /** What Extract unpacks, in the picked order, a split RAR set by its first part alone. */
  archives: T[]
  /**
   * How many picked rows Extract leaves alone and says so: folders, plain files, and documents
   * (`.docx`, `.jar`) picked with anything else. ❌ Not the later parts of a set that extracts.
   */
  skipped: number
}

/**
 * Splits `rows` into the archives Extract takes and how many it skips. A document or package is a
 * zip only on the inside, so it counts when it's the ONE picked row, where nothing else can be meant.
 */
export function extractSelection<T extends ExtractCandidate>(rows: readonly T[]): ExtractSelection<T> {
  const archives: T[] = []
  const laterParts: T[] = []
  let skipped = 0
  for (const row of rows) {
    if (isExtractable(row, rows.length === 1)) archives.push(row)
    else if (!row.isDirectory && isArchiveContinuationName(row.name)) laterParts.push(row)
    else skipped += 1
  }
  const sets = new Set(archives.map((row) => setKeyOf(row.path)))
  for (const part of laterParts) if (!sets.has(setKeyOf(part.path))) skipped += 1
  return { archives, skipped }
}

/** Whether `rows` hold anything Extract takes. */
export function holdsExtractableArchive(rows: readonly ExtractCandidate[]): boolean {
  return rows.some((row) => isExtractable(row, rows.length === 1))
}

function isExtractable(row: ExtractCandidate, alone: boolean): boolean {
  if (row.isDirectory) return false
  const format = enterFormatOf(row)
  return format === 'zip' || (format === 'ooxml' && alone) || isConfirmedSfxArchive(row.path)
}

/** One key for every part of a RAR set: the path up to `.partN.rar`, `.rar`, or `.rNN`. The first part
 *  of a self-extracting set is an `.exe`, with the plain names after it. */
function setKeyOf(path: string): string {
  return path.toLowerCase().replace(/(\.part\d+)?\.(exe|rar|r\d\d)$/, '')
}
