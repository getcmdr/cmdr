/**
 * What the "Go to folder" list shows for a typed folder NAME, which row is highlighted, and what
 * Enter opens. The rows and their order are the backend's (`cmdr_fs::go_to_name`); this holds
 * what happens between a keystroke and the answers to it.
 *
 * ❗ **Enter opens the highlighted row, always.** So nothing is highlighted while the rows on
 * screen belong to older text, a later answer only adds rows below the ones on screen, and an
 * Enter pressed before there's a row waits for one, {@link ENTER_LIMIT_MS} at most.
 */

import type { FoundPlace, FoundPlaces, GoToPathResolution } from '#lib/ipc/bindings.js'

/** How long the first row's place is held for what the text names in the current folder. */
export const NAMED_HERE_HOLD_MS = 200
/** How long an Enter pressed too early waits for something to open. */
export const ENTER_LIMIT_MS = 1500
/** How many rows Page Up and Page Down move. */
const PAGE = 9

/** The pinned "Search files for…" row. */
export const SEARCH_ROW = 'search'

/** The highlighted row: an index into `rows`, the search row, or nothing. */
export type Selection = number | typeof SEARCH_ROW | null

export type Pick = { kind: 'place'; place: FoundPlace } | { kind: 'search'; text: string }

interface Sources {
  /** What the text names in the current folder, `null` when nothing or when nobody can say. */
  resolve: (text: string) => Promise<GoToPathResolution | null>
  /** The ranked rows. `wait`: however long the visited folders take. */
  find: (text: string, namedHere: GoToPathResolution | null, wait: boolean) => Promise<FoundPlaces>
  /** Enter's pick, or a wait that ended in one. */
  onPick: (pick: Pick) => void
}

/**
 * `asking`: the rows on screen are for older text. `adding`: they're for this text, and more may
 * come below. `done`: this is all there is.
 */
type Phase = 'asking' | 'adding' | 'done'

const NOTHING: FoundPlaces = { rows: [], more: false, visitsPending: false }

export function createFolderLookup({ resolve, find, onPick }: Sources) {
  let text = $state('')
  let rows = $state.raw<FoundPlace[]>([])
  let more = $state(false)
  let phase = $state<Phase>('done')
  let selection = $state<Selection>(null)
  let waiting = $state(false)
  /** Counts the answers that replaced the list, so a row's id is never reused for another row. */
  let answer = $state(0)

  /** Bumped by every question: an answer to an older one is dropped. */
  let asked = 0
  /** Arrow presses made before the first answer, for when it's in. */
  let earlyMoves: number[] = []
  let enterTimer: ReturnType<typeof setTimeout> | undefined
  /** The look into the current folder under way. A hung drive gets one at a time, ❌ never one a keystroke. */
  let looking: Promise<unknown> = Promise.resolve()

  function lookHere(question: number, wanted: string): Promise<GoToPathResolution | null> {
    const look = looking.then(() => (question === asked ? resolve(wanted) : null)).catch(() => null)
    looking = look
    return look
  }

  function stopWaiting(): void {
    waiting = false
    clearTimeout(enterTimer)
  }

  /** The row to highlight when the person hasn't picked one. */
  function firstChoice(): Selection {
    if (rows.length > 0) return 0
    // Search only once it's known that there's nothing better to offer.
    return phase === 'done' ? SEARCH_ROW : null
  }

  function settleSelection(): void {
    selection ??= firstChoice()
    if (waiting && selection !== null) enter()
  }

  function append(late: FoundPlaces): void {
    const shown = rows
    rows = [...shown, ...late.rows.filter((row) => !shown.some(({ path }) => path === row.path))]
    more ||= late.more
  }

  async function ask(next: string): Promise<void> {
    const question = ++asked
    const current = (): boolean => question === asked
    const wanted = next.trim()
    text = wanted
    phase = 'asking'
    selection = null
    earlyMoves = []
    stopWaiting()
    const findOr = (namedHere: GoToPathResolution | null, wait: boolean): Promise<FoundPlaces> =>
      find(wanted, namedHere, wait).catch(() => NOTHING)

    const here = lookHere(question, wanted)
    let holdTimer: ReturnType<typeof setTimeout> | undefined
    const held = await Promise.race([
      here.then((namedHere) => ({ namedHere })),
      new Promise<null>((done) => {
        holdTimer = setTimeout(() => {
          done(null)
        }, NAMED_HERE_HOLD_MS)
      }),
    ])
    clearTimeout(holdTimer)
    if (!current()) return
    const first = await findOr(held?.namedHere ?? null, false)
    if (!current()) return

    rows = first.rows
    more = first.more
    answer++
    phase = held === null || first.visitsPending ? 'adding' : 'done'
    selection = firstChoice()
    for (const by of earlyMoves) move(by)
    earlyMoves = []
    settleSelection()
    if (phase === 'done') return

    const add = async (late: Promise<FoundPlaces>): Promise<void> => {
      const found = await late
      if (!current()) return
      append(found)
      settleSelection()
    }
    await Promise.all([
      held === null && add(here.then((namedHere) => (namedHere ? findOr(namedHere, false) : NOTHING))),
      first.visitsPending && add(findOr(held?.namedHere ?? null, true)),
    ])
    if (!current()) return
    phase = 'done'
    settleSelection()
  }

  /** ↑ and ↓ go around, a page stops at the ends. */
  function move(by: number): void {
    if (phase === 'asking') {
      earlyMoves.push(by)
      return
    }
    const last = rows.length
    const at = selection === SEARCH_ROW ? last : selection
    let to: number
    if (at === null) to = by > 0 ? 0 : last
    else if (Math.abs(by) === 1) to = (at + by + last + 1) % (last + 1)
    else to = Math.max(0, Math.min(last, at + by))
    selection = to === last ? SEARCH_ROW : to
  }

  function enter(): void {
    if (phase !== 'asking' && selection !== null) {
      stopWaiting()
      onPick(selection === SEARCH_ROW ? { kind: 'search', text } : { kind: 'place', place: rows[selection] })
      return
    }
    if (waiting) return
    waiting = true
    enterTimer = setTimeout(stopWaiting, ENTER_LIMIT_MS)
  }

  return {
    get rows() {
      return rows
    },
    get more() {
      return more
    },
    get phase() {
      return phase
    },
    get selection() {
      return phase === 'asking' ? null : selection
    },
    get waiting() {
      return waiting
    },
    get answer() {
      return answer
    },
    ask,
    move,
    pageBy: (direction: 1 | -1) => {
      move(direction * PAGE)
    },
    enter,
    /** The pointer moved onto a row. */
    point: (row: number | typeof SEARCH_ROW) => {
      if (phase !== 'asking') selection = row
    },
    /** The text isn't a name any more, or the dialog closes: drop every answer still coming. */
    clear: () => {
      asked++
      text = ''
      rows = []
      more = false
      phase = 'done'
      selection = null
      earlyMoves = []
      stopWaiting()
    },
  }
}
