/**
 * The review on screen and the person's word for its deletes past the limit ("Delete 12 items
 * anyway"), held together because the word is for that one plan.
 *
 * It names the plan by `SyncReview.planRevision`, for the next Start alone. ❌ Never kept anywhere
 * else (no preset, last setting, or proposal holds it), and it's gone with every change (`takeBack`,
 * before the change goes out) and every new review (`show`). The backend holds the start to the plan
 * named, so one that slips through is refused there, not run.
 */

import type { SyncReview } from '#lib/tauri-commands/sync.js'
import { removalsToAcceptOf } from './sync-labels'

export function createShownReview() {
  let review = $state.raw<SyncReview | null>(null)
  let word = $state<number | null>(null)
  const removals = $derived(removalsToAcceptOf(review))
  const acceptedPlan = $derived(removals !== null && word === review?.planRevision ? word : null)

  return {
    get review() {
      return review
    },
    /** The deletes past the limit the switch asks about, or `null` where there's no switch. */
    get removals() {
      return removals
    },
    /** The plan accepted, when it's the one shown: what Start names. `null` while the switch is off. */
    get acceptedPlan() {
      return acceptedPlan
    },
    /** The switch is on. */
    get accepted() {
      return acceptedPlan !== null
    },
    /** The guards stop the plan shown and nobody's word lets it through: Start stays disabled. */
    get blocked() {
      return review === null || (review.guards.refusals.length > 0 && acceptedPlan === null)
    },
    /** The one way a review reaches the screen: a new one is a new question. */
    show(next: SyncReview | null) {
      word = null
      review = next
    },
    /** What was accepted was the plan as it stood; it's about to be another. */
    takeBack() {
      word = null
    },
    /** The person's word for the plan shown, or none. Nothing to accept takes none. */
    accept(on: boolean) {
      word = on && removals !== null ? (review?.planRevision ?? null) : null
    },
  }
}
