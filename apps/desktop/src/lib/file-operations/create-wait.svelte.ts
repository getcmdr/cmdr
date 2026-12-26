/**
 * What a new-folder / new-file dialog shows while its create waits for a share
 * that dropped, and how its Cancel reaches that wait.
 *
 * The backend says it (smart backend): an instant op waiting out an outage
 * reports `activity.waitingOn: 'reconnecting'` with the volume's name on its
 * `write-progress` (`crates/cmdr-operations/src/instant_outage.rs`), under the
 * operation id the `StillRunning` reply carried (`create-submission.svelte.ts`).
 * This reads it through the operation's session, the same one the queue row
 * reads, so the two can't disagree, and cancels through it too.
 */

import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { CreateSubmission } from './create-submission.svelte'
import { bindOperationSession } from './operation-session/bind-operation-session.svelte'
import { waitLineFor } from './transfer/transfer-stall'

export interface CreateWait {
  /** The volume the create is waiting to come back, or `null` while it isn't waiting (or isn't past its deadline yet). */
  readonly waitingFor: string | null
  /** Whether that volume's share is back only once the person opens it again. */
  readonly openByHand: boolean
  /** The footer's left button label: Close while a slow create carries on regardless, else Cancel. */
  readonly cancelButtonKey: MessageKey
  /** The footer's left button: stops a wait for a dropped share (nothing gets made), then closes. */
  readonly pressCancel: () => void
}

/**
 * Binds a new-folder / new-file dialog to its submission's operation. Call from a component's init.
 * Escape and the other ways out still only close: the wait carries on in the background.
 */
export function bindCreateWait(submission: CreateSubmission, close: () => void): CreateWait {
  const session = bindOperationSession(() => submission.operationId)
  const wait = (): { volumeName: string; openByHand: boolean } | null => {
    if (submission.phase !== 'stillCreating') return null
    const line = waitLineFor(session.current?.progress?.activity)
    return line?.kind === 'reconnecting' ? line : null
  }
  const waitingFor = (): string | null => wait()?.volumeName ?? null
  return {
    get waitingFor(): string | null {
      return waitingFor()
    },
    get openByHand(): boolean {
      return wait()?.openByHand ?? false
    },
    get cancelButtonKey(): MessageKey {
      return submission.phase === 'stillCreating' && waitingFor() === null
        ? 'fileOperations.button.close'
        : 'fileOperations.button.cancel'
    },
    pressCancel: (): void => {
      if (waitingFor() !== null) void session.current?.cancel()
      close()
    },
  }
}
