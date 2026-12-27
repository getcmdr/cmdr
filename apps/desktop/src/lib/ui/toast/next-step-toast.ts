/**
 * Toasts that ask the person to do something before it works: "Close that app, then try again".
 * They stay up for `NEXT_STEP_TOAST_MS`, since someone who looked away would otherwise miss both
 * what happened and what to do, and they go once it did work. `ui/DETAILS.md` § Toast system says
 * which messages count.
 */

import { dismissToast, getToasts, NEXT_STEP_TOAST_MS } from './toast-store.svelte'

/**
 * The options of such a toast, spread into `addToast`'s. The `id` isn't optional: it names what was
 * tried, so a second refusal replaces the first, and the try that works takes it down, by saying so
 * under the same id or through {@link retireNextStepToast}.
 */
export function nextStepToast(id: string): { id: string; timeoutMs: number } {
  return { id, timeoutMs: NEXT_STEP_TOAST_MS }
}

/**
 * What `id` asked for isn't needed anymore: it worked. Only a toast that would go by itself: a
 * persistent one under a shared id is a hint or a question of its own.
 */
export function retireNextStepToast(id: string): void {
  if (getToasts().some((toast) => toast.id === id && toast.dismissal === 'transient')) dismissToast(id)
}
