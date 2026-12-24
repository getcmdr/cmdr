/**
 * The open "Tell me about this" card: one at a time, fed by its request's channel.
 *
 * `openAboutThis` starts a request; each event folds in through `applyAboutEvent`, which drops anything that isn't
 * this card's. `closeAboutThis` cancels the request (❌ never by dropping the channel: the backend can't see that) and
 * takes the card down. Opening on another item while a card is up closes the first one first, so its late events land
 * nowhere.
 *
 * ❗ The card shows on its first frame after the grace, the way the context menu does: once the plan and the verdict's
 * answer (planned or not, which the backend sends right after the plan) are in and `GRACE_MS` has passed (or the facts
 * settled, or the card is unavailable), so the rows that answer at once are already there and the dialog opens at its
 * size, with the verdict's place reserved or not from the first frame. `SHOW_ANYWAY_MS` caps the wait for a plan
 * that's slow to come.
 */

import { tick } from 'svelte'
import type { AboutAction, AboutHandOff } from '#lib/ipc/bindings.js'
import { startAbout, type AboutRequestHandle } from '#lib/tauri-commands/index.js'
import { applyAboutEvent, emptyCard, type AboutCardData, type AboutGoTarget, type AboutSubject } from './about-card'
import { trackAboutUsed, type AboutExit, type AboutUsageContext } from './about-analytics'
import { expectedVerdictPlace, type VerdictPlace } from './about-verdict'
import { getSetting, setSetting } from '#lib/settings/index.js'
import { getAppLogger } from '#lib/logging/logger.js'

const log = getAppLogger('aboutThis')

/** The context menu's grace (`menu/context_menu_facts.rs` `GRACE`): what answers inside it is there on frame one. */
export const GRACE_MS = 100
/** Past this with no plan, the card shows what it has (its title and placeholders). */
export const SHOW_ANYWAY_MS = 1500

interface AboutThisState {
  /** The card being gathered, or `null`. */
  card: AboutCardData | null
  /** Whether the dialog is on screen yet (see the grace above). */
  shown: boolean
  /** Whether the opener can open Change attributes on the item: the Permissions line is then a button. */
  changesAttributes: boolean
}

/** The card. Read it; change it only through `openAboutThis` / `closeAboutThis`. */
export const aboutThisState: AboutThisState = $state({ card: null, shown: false, changesAttributes: false })

/**
 * What the card's rows and actions do, which only the opener knows (the pane, its explorer). Both run AFTER the card
 * closes, so focus lands where the action went.
 */
export interface AboutHooks {
  /** Takes the pane to a place a row names (a folder's child, an app's Library folder). */
  goTo: (target: AboutGoTarget) => void
  /** Does one of the footer's actions for the card's subject, bar the one below. */
  act: (action: Exclude<AboutAction, { type: 'continueInAskCmdr' }>, subject: AboutSubject) => void
  /**
   * "Continue in Ask Cmdr": opens a new chat on the card the backend kept (`handOff`), or on the item alone when it had
   * nothing to keep (`null`: the card was still waiting for its plan).
   */
  continueInAskCmdr: (from: { subject: AboutSubject; handOff: AboutHandOff | null }) => void
  /**
   * Opens Change attributes on the card's item (its Permissions line). Absent where the item's
   * place can't change attributes, so the line is plain text there.
   */
  changeAttributes?: () => void
}

let running: AboutRequestHandle | null = null
/** The open card's hooks: the opener's, since only it knows the pane. */
let hooks: AboutHooks | null = null
/** What the open card reports when it closes; `null` for a card no opener described (the gallery's). */
let usage: AboutUsageContext | null = null
let graceOver = false
let timers: ReturnType<typeof setTimeout>[] = []

function clearTimers(): void {
  for (const timer of timers) clearTimeout(timer)
  timers = []
}

/** Shows the card once it has something worth a first frame. */
function showIfReady(): void {
  const card = aboutThisState.card
  if (!card || aboutThisState.shown) return
  const placed = card.plan !== null && card.verdict !== null
  if (card.unavailable !== null || card.settled || (graceOver && placed)) aboutThisState.shown = true
}

/**
 * Opens the card for `subject`, closing any card already up. `openerHooks` do what its rows and actions ask, and
 * `usageContext` is what its `tell_me_about_used` event says about how it was opened (`about-analytics.ts`).
 */
export function openAboutThis(
  subject: AboutSubject,
  openerHooks: AboutHooks | null = null,
  usageContext: AboutUsageContext | null = null,
): void {
  closeAboutThis()
  hooks = openerHooks
  usage = usageContext
  aboutThisState.changesAttributes = openerHooks?.changeAttributes !== undefined
  const handle = startAbout(subject, (event) => {
    const card = aboutThisState.card
    if (!card) return
    const next = applyAboutEvent(card, event)
    if (next === card) return
    aboutThisState.card = next
    showIfReady()
  })
  running = handle
  aboutThisState.card = emptyCard(handle.requestId, subject)
  timers.push(
    setTimeout(() => {
      graceOver = true
      showIfReady()
    }, GRACE_MS),
    setTimeout(() => {
      if (aboutThisState.card) aboutThisState.shown = true
    }, SHOW_ANYWAY_MS),
  )
}

/** Closes the card, then takes the pane to `target` (Enter on a row that names a place). */
export function goToFromCard(target: AboutGoTarget): void {
  const opener = hooks
  closeCard({ type: 'goTo' })
  opener?.goTo(target)
}

/**
 * Closes the card, then does `action` for its subject (a footer button or a "More" row). Closing first is what puts
 * focus where the action went: the pane, the delete dialog, Finder, the browser.
 *
 * ❗ The action waits for the card to be GONE (`tick()`), not only closed in state: until its dialog unmounts it's
 * still in the open-dialogs inventory, and the delete flow refuses to start behind an open dialog ("Something else is
 * open here").
 */
export function actFromCard(action: AboutAction): void {
  if (action.type === 'continueInAskCmdr') {
    continueFromCard()
    return
  }
  const opener = hooks
  const subject = aboutThisState.card?.subject
  closeCard({ type: 'action', action: action.type })
  if (!subject || !opener) return
  void tick().then(() => {
    opener.act(action, subject)
  })
}

/**
 * "Continue in Ask Cmdr": the backend keeps the card and its AI take as they stand, and the opener starts a chat on
 * them. The card leaves the screen at once; only its `about_cancel` waits, ❗ because a cancelled card can't be kept.
 */
function continueFromCard(): void {
  const opener = hooks
  const subject = aboutThisState.card?.subject
  const kept = running?.handOff() ?? Promise.resolve(null)
  closeCard({ type: 'action', action: 'continueInAskCmdr' }, kept)
  if (!subject || !opener) return
  void Promise.all([kept, tick()]).then(([handOff]) => {
    opener.continueInAskCmdr({ subject, handOff })
  })
}

/**
 * Closes the card, then opens Change attributes on its item (the Permissions line). Waits for the
 * card to be gone, as `actFromCard` does, since the opener refuses behind an open dialog.
 */
export function changeAttributesFromCard(): void {
  const open = hooks?.changeAttributes
  const hasCard = aboutThisState.card !== null
  closeCard({ type: 'changeAttributes' })
  if (!hasCard || !open) return
  void tick().then(open)
}

/**
 * Stops the card's verdict alone (its Stop button): the card stays open, and the text so far stands once the backend
 * answers `stopped`. A no-op with no card up or no verdict in flight.
 */
export function stopAboutVerdict(): void {
  if (running) void running.stopVerdict()
}

/**
 * Where the AI take will most likely go, from the settings (`expectedVerdictPlace`), read fresh for each card: the
 * place its first frame reserves when it shows before the backend's gate answers.
 */
export function expectedTakePlace(): VerdictPlace {
  return expectedVerdictPlace({ provider: getSetting('ai.provider'), verdictOn: getSetting('aboutThis.aiVerdict') })
}

/** Whether the person closed the card's AI hint line (`aboutThis.aiHintDismissed`), read fresh for each card. */
export function aiHintDismissed(): boolean {
  return getSetting('aboutThis.aiHintDismissed')
}

/**
 * The AI hint line's ×: it stays gone on every card from now on, until its Settings > Advanced row turns it back on.
 * The line has already hidden itself, so a failed write costs only its return on the next card.
 */
export function dismissAiHint(): void {
  try {
    setSetting('aboutThis.aiHintDismissed', true)
  } catch (e: unknown) {
    log.warn('remembering the dismissed AI hint broke down: {error}', { error: e })
  }
}

/** Closes the card and stops its gathering and its verdict. A no-op with no card up. */
export function closeAboutThis(): void {
  closeCard({ type: 'closed' })
}

/**
 * Closes the card, reporting how the person left it (once per card: a second close finds no card). With `cancelAfter`,
 * the request is cancelled once that settles.
 */
function closeCard(exit: AboutExit, cancelAfter?: Promise<unknown>): void {
  const card = aboutThisState.card
  if (card && usage) trackAboutUsed(card, usage, exit)
  const run = running
  if (run && cancelAfter) void cancelAfter.then(() => run.cancel())
  else if (run) void run.cancel()
  running = null
  hooks = null
  usage = null
  clearTimers()
  graceOver = false
  aboutThisState.card = null
  aboutThisState.shown = false
  aboutThisState.changesAttributes = false
}
