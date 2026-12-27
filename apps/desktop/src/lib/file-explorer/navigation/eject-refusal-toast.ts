/**
 * The toast of a refused eject, unmount, or disconnect, for every surface that asks for one. One
 * per thing tried: a second refusal replaces it, and {@link retireEjectRefusal} takes it down once
 * the thing went.
 */

import { addToast } from '#lib/ui/toast/index.js'
import { nextStepToast, retireNextStepToast } from '#lib/ui/toast/next-step-toast.js'
import { ejectRefusalNamesNextStep, ejectRefusalReport } from './eject-error-messages'

const toastId = (tried: string) => `eject-refused:${tried}`

/** `tried` is what the person asked to let go: a volume's id. `message` is the whole sentence. */
export function raiseEjectRefusal(tried: string, message: string, error: unknown): void {
  const id = toastId(tried)
  addToast(message, {
    level: 'error',
    report: ejectRefusalReport(error),
    ...(ejectRefusalNamesNextStep(error) ? nextStepToast(id) : { id }),
  })
}

export function retireEjectRefusal(tried: string): void {
  retireNextStepToast(toastId(tried))
}
