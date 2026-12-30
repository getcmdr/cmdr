/**
 * Tab in the "Go to folder" box: completing the path that's typed, and the folders to choose from
 * when several fit. What fits is the backend's answer (`cmdr_fs::path_completion`); this holds what
 * happens between a key and that answer.
 *
 * ❗ **Tab must never trap anyone in the box.** It's taken only while it can still do something
 * (`takesTab`); once an answer had nothing, the focus moves on as that Tab
 * would have, and a second Tab during the wait moves on at once.
 *
 * ❗ **An answer belongs to the text it was asked for.** Typing on ends the read behind it.
 */

import type { CompletedFolder, CompletionAsk, PathCompletion as Answer } from '#lib/ipc/bindings.js'
import { canCompletePath, folderPart } from './place-text'

/** How long a read runs before the dialog says that it's looking: a local folder is quicker. */
export const LOOKING_AFTER_MS = 200
/** The backend answers within 2 s. This is for when even that doesn't come. */
export const ANSWER_LIMIT_MS = 2500

interface Sources {
  ask: (asked: { text: string; how: CompletionAsk; question: string }) => Promise<Answer>
  /** Nobody waits for `question` any more. */
  stop: (question: string) => void
  /** Puts `text` in the box, the caret at its end. */
  fill: (text: string) => void
  /** Moves the focus on, as a Tab that's nobody else's does. */
  moveOn: () => void
  /** The list went away for a text that's still in the box. */
  onListGone: () => void
}

/** What the last answer said about the text in the box, when it wasn't a list or a new text. */
type Outcome = 'nothing' | 'noAnswer' | null

export function createPathCompletion({ ask, stop, fill, moveOn, onListGone }: Sources) {
  /** The text the state below is about. */
  let text = $state('')
  let folders = $state.raw<CompletedFolder[]>([])
  let total = $state(0)
  let selection = $state<number | null>(null)
  /** The text the list on screen was made for: an older one keeps its rows until the next answer. */
  let listedFor = $state('')
  /** Whether Tab found all these folders share: another one could fill in nothing more. */
  let settled = $state(false)
  let looking = $state<'quietly' | 'visibly' | null>(null)
  let outcome = $state<Outcome>(null)
  /** Counts the lists, so a row's id is never reused for another row. */
  let answer = $state(0)

  /** The question under way, or the one whose list is up. */
  let question: string | null = null
  let lookingTimer: ReturnType<typeof setTimeout> | undefined

  function endQuestion(): void {
    if (question !== null) stop(question)
    question = null
    looking = null
    clearTimeout(lookingTimer)
  }

  function dropList(): void {
    folders = []
    total = 0
    selection = null
    settled = false
  }

  /** The answer to `asked`, or `null` once something newer made it nobody's. */
  async function answerTo(asked: string, how: CompletionAsk): Promise<Answer | null> {
    const mine = crypto.randomUUID()
    question = mine
    let limit: ReturnType<typeof setTimeout> | undefined
    const late = new Promise<Answer>((done) => {
      limit = setTimeout(() => {
        done({ kind: 'noAnswer' })
      }, ANSWER_LIMIT_MS)
    })
    const found = await Promise.race([
      ask({ text: asked, how, question: mine }).catch((): Answer => ({ kind: 'nothing' })),
      late,
    ])
    clearTimeout(limit)
    return question === mine ? found : null
  }

  function show(list: Extract<Answer, { kind: 'several' }>): void {
    folders = list.folders
    total = list.total
    selection = null
    answer++
  }

  function fillIn(filled: string): void {
    if (filled === text) return
    text = filled
    fill(filled)
  }

  async function complete(): Promise<void> {
    looking = 'quietly'
    lookingTimer = setTimeout(() => {
      looking = 'visibly'
    }, LOOKING_AFTER_MS)
    const found = await answerTo(text, 'fill')
    if (found === null) return
    looking = null
    clearTimeout(lookingTimer)
    if (found.kind === 'several') {
      show(found)
      settled = true
      listedFor = found.text
      fillIn(found.text)
      return
    }
    const hadList = folders.length > 0
    endQuestion()
    dropList()
    if (found.kind === 'filled') {
      fillIn(found.text)
      return
    }
    outcome = found.kind
    if (hadList) onListGone()
    if (found.kind === 'nothing') moveOn()
  }

  async function narrow(): Promise<void> {
    const found = await answerTo(text, 'narrow')
    if (found === null) return
    if (found.kind === 'several') {
      show(found)
      listedFor = text
      return
    }
    endQuestion()
    dropList()
    onListGone()
  }

  function clear(): void {
    endQuestion()
    dropList()
    outcome = null
  }

  /** Whether Tab has something to do for the text in the box. Otherwise it's the dialog's own Tab. */
  function takesTab(): boolean {
    if (looking !== null || outcome !== null) return false
    if (folders.length > 0) {
      if (selection !== null) return folders[selection].text !== null
      if (settled) return false
    }
    return canCompletePath(text)
  }

  return {
    get folders() {
      return folders
    },
    get total() {
      return total
    },
    /** Whether the rows belong to older text. */
    get stale() {
      return listedFor !== text
    },
    get selection() {
      return selection
    },
    /** Whether a read takes long enough to say so. */
    get looking() {
      return looking === 'visibly'
    },
    /** Whether the drive didn't answer for the text in the box. */
    get unanswered() {
      return outcome === 'noAnswer'
    },
    get answer() {
      return answer
    },
    get takesTab() {
      return takesTab()
    },
    /** Tab, while {@link takesTab}. */
    tab: () => {
      if (!takesTab()) return
      const picked = selection === null ? null : folders[selection].text
      if (picked === null) {
        void complete()
        return
      }
      clear()
      fillIn(picked)
    },
    /** Tab went to somebody else: whoever left the box doesn't wait for it to be filled in. */
    left: () => {
      if (looking !== null) endQuestion()
    },
    /** The box says something new, by hand. */
    typed: (next: string) => {
      if (next === text) return
      const sameFolder = folders.length > 0 && folderPart(next) === folderPart(text)
      text = next
      outcome = null
      if (!sameFolder) {
        clear()
        return
      }
      // ❗ The list's question isn't stopped here: the backend narrows from the folders it holds for it.
      looking = null
      clearTimeout(lookingTimer)
      selection = null
      settled = false
      void narrow()
    },
    /** ↑ and ↓ go around, a page stops at the ends. */
    move: (by: number) => {
      const last = folders.length - 1
      if (last < 0 || listedFor !== text) return
      const from = selection ?? (by > 0 ? -1 : last + 1)
      const to = from + by
      selection = Math.abs(by) === 1 ? (to + last + 1) % (last + 1) : Math.max(0, Math.min(last, to))
    },
    /** The dialog closes, or its pane shows another folder: nothing here holds any more. */
    clear,
  }
}
