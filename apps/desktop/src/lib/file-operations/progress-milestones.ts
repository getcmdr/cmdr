/**
 * When a running write operation tells a screen reader how far it's got: at each quarter (25%,
 * 50%, 75%), once, through the progress dialog's polite live region. The bars themselves aren't
 * live (NVDA beeps any visible progress bar's change, Narrator and VoiceOver say nothing until
 * focus lands on one), and a line per tick would bury everything else the reader says. 100% is
 * the done title's to say (`ModalDialog`'s `announceTitleChanges`).
 */

/** The quarters said aloud, as whole percents, in ascending order. */
export const PROGRESS_MILESTONES: readonly number[] = [25, 50, 75]

/**
 * The milestone to say now, or `null`: the HIGHEST one at or under `fraction` and above
 * `lastSaid` (0 before any), so a jump across two says one line.
 */
export function crossedMilestone(lastSaid: number, fraction: number): number | null {
  if (!Number.isFinite(fraction)) return null
  const percent = Math.floor(fraction * 100)
  let crossed: number | null = null
  for (const milestone of PROGRESS_MILESTONES) {
    if (milestone > lastSaid && milestone <= percent) crossed = milestone
  }
  return crossed
}

/** How far the work is, as the readout's bars show it: the bytes when their total is known, else the count. */
export function progressFraction(work: {
  bytesDone: number
  bytesTotal: number
  filesDone: number
  filesTotal: number
}): number | null {
  if (work.bytesTotal > 0) return work.bytesDone / work.bytesTotal
  if (work.filesTotal > 0) return work.filesDone / work.filesTotal
  return null
}
