/**
 * Which two files "Compare by content" (⇧F3) compares, decided from what the panes show.
 *
 * Total Commander's rule: two files selected in the focused pane are the pair; otherwise it's the
 * file under the cursor in each pane (left first). Pure, so every refusal is a unit test; reading
 * the panes is `lib/file-explorer/selection/compare-by-content.ts`'s job.
 */

/** One side of a compare, as `compareOpen` takes it. */
export interface CompareInput {
  path: string
  volumeId: string
}

/** A pane entry the rule looks at: what it is, and the volume it lives on. */
export interface CompareCandidate extends CompareInput {
  name: string
  isDirectory: boolean
}

/** Why there is no pair: fewer than two files, a third selected, or a folder (or `..`) in the way. */
export type CompareRefusal = 'needsTwoFiles' | 'tooMany' | 'directory'

export interface CompareInputsRead {
  /** The focused pane's selected entries; empty when nothing is selected. */
  focusedSelected: readonly CompareCandidate[]
  /** The entry under each pane's cursor, `null` for a pane with none. */
  leftCursor: CompareCandidate | null
  rightCursor: CompareCandidate | null
}

export type CompareInputs = { left: CompareInput; right: CompareInput } | { refuse: CompareRefusal }

/** A folder or the `..` row: there's no content to compare. */
function isNotAFile(entry: CompareCandidate): boolean {
  return entry.isDirectory || entry.name === '..'
}

function toInput({ path, volumeId }: CompareCandidate): CompareInput {
  return { path, volumeId }
}

export function resolveCompareInputs({ focusedSelected, leftCursor, rightCursor }: CompareInputsRead): CompareInputs {
  if (focusedSelected.length > 2) return { refuse: 'tooMany' }
  if (focusedSelected.length === 2) {
    const [first, second] = focusedSelected
    if (isNotAFile(first) || isNotAFile(second)) return { refuse: 'directory' }
    return { left: toInput(first), right: toInput(second) }
  }
  // Zero or one selected: the cursor files, as if nothing were marked.
  if (!leftCursor || !rightCursor) return { refuse: 'needsTwoFiles' }
  if (isNotAFile(leftCursor) || isNotAFile(rightCursor)) return { refuse: 'directory' }
  return { left: toInput(leftCursor), right: toInput(rightCursor) }
}
