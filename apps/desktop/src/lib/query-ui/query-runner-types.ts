/** What the dialog's run controller (`query-runner.svelte.ts`) offers and needs. */

import type { SvelteSet } from 'svelte/reactivity'
import type { QueryDialogConfig } from './query-dialog-config'
import type { LiveRunView } from './query-stream'

/** Why a run is happening, for the two rules that care. */
export interface RunOptions {
  /**
   * True only from `runAiSearch`, after the translation has populated state: that
   * branch keeps `lastAiPrompt` / `lastAiCaveat`, every other one clears them.
   */
  fromAiTranslation?: boolean
  /**
   * True when the debounce fired this run rather than the user. An auto-applied run
   * NEVER streams: streaming means walking ground the index doesn't cover, and a user
   * typing six characters would start and abandon five multi-minute walks
   * (`docs/specs/unindexed-search-plan.md` Decision 7).
   */
  fromAutoApply?: boolean
}

export interface QueryRunnerDeps<E> {
  /** Reads the consumer's live config. Called fresh on every access; never cached. */
  getConfig: () => QueryDialogConfig<E>
  /** Live mirror of the `search.autoApply` setting. */
  isAutoApplyEnabled: () => boolean
  /** Brings the cursor row into view once results have rendered. */
  scrollCursorIntoView: () => void
}

/**
 * Every member is a function PROPERTY, not a method: the dialog hands them straight to
 * child components as callbacks, and method signatures trip `@typescript-eslint/unbound-method`.
 */
export interface QueryRunner {
  /** Whether a run's results are the current content (vs. the empty state). */
  readonly hasSearched: boolean
  /**
   * Back to "nothing has been asked yet", for ⌘N: drops the rows and every answer still out,
   * an AI translation's included.
   */
  resetToEmptyState: () => void
  /**
   * An auto-applied answer is on its way: waiting out the pause in typing, or asked for. The
   * rows of the question before stay on screen meanwhile, so the list doesn't blink.
   */
  readonly answerDue: boolean
  /**
   * Whether the rows in state answer what the bar asks. ❗ While they don't, nothing may open,
   * count, or read them out: they're only there to hold the place of the answer that's due.
   */
  readonly rowsAreCurrent: boolean
  /** Drops the rows when they came from another mode, scope, folder, or drive than the dialog is on now. */
  dropRowsFromElsewhere: () => void
  /** Something else was loaded into the bar: drops the rows and whatever was still to answer. */
  forgetRun: () => void
  /** Reset hook for the prefill path, which goes back to the empty state until its run. */
  setHasSearched: (value: boolean) => void
  /** Filter-chip names the AI just touched, flashed for `AI_HIGHLIGHT_FLASH_MS`. */
  readonly highlightedFields: SvelteSet<string>
  /**
   * The live run's phase, counters, and end state, or `null` when the last run wasn't
   * a streaming one. Survives the run's end so the list can stay labelled.
   */
  readonly live: LiveRunView | null
  /**
   * Stops a running live search and the work behind it. Returns whether THIS ask is the
   * one that stopped it, which is what makes Escape a two-step (first stops, then
   * closes). Once per run: a run whose terminal event never arrives would otherwise
   * answer `true` forever and leave the dialog un-closable by keyboard.
   */
  cancelLive: () => boolean
  /**
   * Adopts a run the consumer kept alive across this dialog's last close, and reports
   * whether there was one.
   *
   * Called once on mount, BEFORE the reopen-with-results decision: a fresh run would
   * supersede the live one and strand whatever it was still feeding, so adopting has
   * to win.
   */
  resumeLive: () => boolean
  /**
   * Whether the list holds fewer rows than the run found and a page could still add some.
   * Plain, not reactive: the cursor keys read it at the moment of the key press.
   */
  readonly hasMoreResults: boolean
  /**
   * The list's end is in view: ask the last run's question again for one page more
   * (`result-paging.ts`). A no-op while a page is in flight, when there's nothing more,
   * and after a page came back adding nothing (until the total moves). Every consumer
   * pages; there's no opt-in.
   */
  loadMoreResults: () => void
  /** Debounced auto-apply, behind the AI / setting / IME gates. */
  scheduleSearch: () => void
  /**
   * An auto-apply still waiting on its debounce (started right here) or still out, as the
   * promise of its answer; `null` when neither. An action on the whole result set waits for
   * it, so what's acted on is what the bar asks for. Never rejects.
   */
  settleAutoApply: () => Promise<void> | null
  executeQuery: (options?: RunOptions) => Promise<void>
  runAiSearch: (prompt: string) => Promise<void>
  /** Runs the active mode's query. The `⏎` path, which has no disabled-inputs guard. */
  run: () => void
  /** Same, from a button, which does honor `inputsDisabled`. */
  runFromButton: () => void
  /** Runs an AI translation over whatever the bar holds. */
  runAiFromQuery: () => void
  handleCompositionStart: () => void
  handleCompositionEnd: () => void
  /** Cancels a pending auto-apply so an unmounted dialog stays quiet. */
  dispose: () => void
}
