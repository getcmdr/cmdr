/**
 * Next file and Previous file (N / P, and the viewer bar's Go menu): the window goes on to
 * another file of the folder it was opened from, in the pane's order.
 *
 * The backend knows the folder and where this window is in it (`file_viewer/stepping.rs`).
 * A step asks it to move, then opens the file it answers. ❗ The window has moved by then,
 * whatever the open does: a file that won't open shows why in its place, and the next step
 * goes on past it.
 *
 * Quick steps overlap: each one moves on from the last, and only the newest file is shown.
 * An open it overtook is dropped, its session closed.
 */

import {
  asViewerError,
  viewerCanStep,
  viewerSetStepState,
  viewerStep,
  type ViewerCanStep,
  type ViewerStepDirection,
  type ViewerStepError,
} from '#lib/tauri-commands/index.js'
import { eventMatchesCommand } from '#lib/shortcuts/index.js'
import { addToast, dismissToast } from '#lib/ui/toast/toast-store.svelte.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { Logger } from '#lib/logging/logger.js'

/** What opening the file a step landed on came to. */
export type StepOutcome<Opened> = { kind: 'opened'; opened: Opened } | { kind: 'refused'; error: unknown }

interface ViewerSteppingDeps<Opened> {
  windowLabel: () => string
  /** The page is on its way somewhere else (the first open, a link, a cloud download, a dialog). */
  isBusy: () => boolean
  /** Opens the file, touching no page state. */
  open: (path: string) => Promise<Opened>
  /** Tears the current file down and shows this one, or why it can't be shown. */
  show: (args: { path: string; outcome: StepOutcome<Opened> }) => Promise<void>
  /** Lets go of an opened file a newer step overtook. */
  discard: (opened: Opened) => void
  log: Logger
}

const NOWHERE: ViewerCanStep = { previous: false, next: false }
const TOAST_ID = 'viewer-step'

/** The step a keypress asks for, or `null`. The keys are the registry's, so they can be rebound. */
export function stepForKey(event: KeyboardEvent): ViewerStepDirection | null {
  if (event.isComposing) return null
  if (eventMatchesCommand(event, 'viewer.nextFile')) return 'next'
  if (eventMatchesCommand(event, 'viewer.previousFile')) return 'previous'
  return null
}

/** What the end of the way says: the folder's last or first file, or the selected files'. */
function endKey(direction: ViewerStepDirection, amongSelected: boolean) {
  if (amongSelected) return direction === 'next' ? 'viewer.step.lastSelected' : 'viewer.step.firstSelected'
  return direction === 'next' ? 'viewer.step.lastFile' : 'viewer.step.firstFile'
}

export function createViewerStepping<Opened>(deps: ViewerSteppingDeps<Opened>) {
  /** Which ways there's a file, for the Go menu of the bar this window's page draws. */
  let canStep = $state<ViewerCanStep>(NOWHERE)
  /** The file being opened, `null` while none is. */
  let openingPath = $state<string | null>(null)
  /** Steps on their way, from the key press until the page shows the file. */
  let underway = $state(0)
  /** Counts the moves, so an open knows whether it's still the newest. */
  let latest = 0
  // Moves one at a time, so the file a step gets is the one after the step before it, and
  // shows one at a time, so two files never fight over the page.
  let moves: Promise<unknown> = Promise.resolve()
  let shows: Promise<unknown> = Promise.resolve()

  /**
   * Tells the menu bar which ways this window can step: its own page's bar always, macOS's
   * shared one only from the viewer in front (`force` on focus-gain), as the document history
   * does (`viewer-navigation.svelte.ts`).
   */
  function setCanStep(next: ViewerCanStep, { force = false }: { force?: boolean } = {}): void {
    canStep = next
    if (!force && !document.hasFocus()) return
    viewerSetStepState(next).catch(() => {})
  }

  /** Moves this window on, and answers the file with its place in line. `null` when it can't. */
  async function move(direction: ViewerStepDirection): Promise<{ path: string; turn: number } | null> {
    const answer = await viewerStep(deps.windowLabel(), direction)
    if (answer.status === 'error') {
      explainNoStep(answer.error, direction)
      return null
    }
    setCanStep(answer.data.canStep)
    // "That's the last file" isn't true anymore.
    dismissToast(TOAST_ID)
    latest += 1
    return { path: answer.data.path, turn: latest }
  }

  function explainNoStep(error: ViewerStepError, direction: ViewerStepDirection): void {
    switch (error.kind) {
      case 'notStepping':
        // Opened from somewhere with no folder order (a search result, a link): the keys do nothing.
        return
      case 'atEnd':
        setCanStep({ ...canStep, [direction]: false })
        addToast(tString(endKey(direction, error.amongSelected)), { level: 'info', id: TOAST_ID })
        return
      case 'folderGone':
        setCanStep(NOWHERE)
        addToast(tString('viewer.step.folderGone'), { level: 'info', id: TOAST_ID })
    }
  }

  async function openAt(path: string): Promise<StepOutcome<Opened>> {
    try {
      return { kind: 'opened', opened: await deps.open(path) }
    } catch (error) {
      return { kind: 'refused', error }
    }
  }

  async function takeStep(direction: ViewerStepDirection): Promise<void> {
    const moving = moves.then(() => move(direction))
    moves = moving.catch(() => {})
    let moved: Awaited<ReturnType<typeof move>>
    try {
      moved = await moving
    } catch (error) {
      deps.log.warn('Stepping to the {direction} file didn’t work: {error}', { direction, error })
      return
    }
    if (!moved) return

    const { path, turn } = moved
    const isNewest = () => turn === latest
    openingPath = path
    const outcome = await openAt(path)
    if (isNewest()) openingPath = null
    // A newer open in this window took over.
    if (outcome.kind === 'refused' && asViewerError(outcome.error)?.kind === 'cancelled') return

    const showing = shows.then(async () => {
      if (isNewest()) await deps.show({ path, outcome })
      else if (outcome.kind === 'opened') deps.discard(outcome.opened)
    })
    shows = showing.catch(() => {})
    await showing
  }

  return {
    get canStep() {
      return canStep
    },
    get openingPath() {
      return openingPath
    },

    /** Asks the backend which ways this window can step: once it's up, and on each focus-gain. */
    async refresh({ force = false }: { force?: boolean } = {}): Promise<void> {
      try {
        setCanStep(await viewerCanStep(deps.windowLabel()), { force })
      } catch (error) {
        deps.log.warn('Asking which files are beside this one didn’t work: {error}', { error })
      }
    },

    /**
     * A step is on its way, from the press until its file shows. Whatever else opens a file in
     * this window waits: two opens at once would abandon each other.
     */
    get stepping() {
      return underway > 0
    },

    /** Next or previous file. Quiet while the page is busy. */
    async step(direction: ViewerStepDirection): Promise<void> {
      if (deps.isBusy()) return
      underway += 1
      try {
        await takeStep(direction)
      } finally {
        underway -= 1
      }
    },
  }
}
