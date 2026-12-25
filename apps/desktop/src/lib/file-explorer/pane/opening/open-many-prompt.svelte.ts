/**
 * "Open 120 files?": the question in front of a big selection's Enter. A module store, so the
 * pane asks and awaits while the main page's one `OpenManyPrompt` shows the dialog.
 */

let question = $state.raw<{ count: number; answer: (open: boolean) => void } | null>(null)

/** The number of files being asked about, or `null` when nothing is. */
export function openManyCount(): number | null {
  return question?.count ?? null
}

/** Asks whether to open `count` files. A second question answers the first one no. */
export function askToOpenMany(count: number): Promise<boolean> {
  answerOpenMany(false)
  return new Promise((resolve) => {
    question = { count, answer: resolve }
  })
}

/** The person's answer. Does nothing when no question is up. */
export function answerOpenMany(open: boolean): void {
  const answered = question
  question = null
  answered?.answer(open)
}
