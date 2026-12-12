/**
 * The clash prompt's "Compare contents" state (#778): which line shows, the run's
 * words, and the start / stop requests, read off the operation's session. Created
 * by `TransferConflictDialog.svelte` (its C and I letters read it too) and rendered
 * by `ConflictCompareLine.svelte`. What shows when is the pure
 * `conflict-compare-view.ts`.
 *
 * Binds the SAME session the prompt's host answers through (the registry refcounts
 * it), so the progress dialog, the main window's prompt, and an agent's comparison
 * all read one run. `bound.current` is `null` for a frame after mount, and in a
 * window with no registry; nothing is offered then.
 */

import { untrack } from 'svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatByteSize } from '#lib/units/index.js'
import type { WriteConflictEvent } from '#lib/tauri-commands/index.js'
import { openCompareWindow } from '#lib/file-compare/open-compare.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { bindOperationSession } from '../operation-session/bind-operation-session.svelte'
import { CONFLICT_KEYS, type DecisionChoice } from '../decision-keys'
import { compareVerdictKey, compareViewFor, type CompareView } from './conflict-compare-view'

const log = getAppLogger('transferProgress')

export interface ConflictCompareState {
  readonly view: CompareView
  /** The verdict's sentence, or `null` while there is none. */
  readonly verdictText: string | null
  /** "Comparing… 1 MB of 4 MB" while it runs, else empty. */
  readonly progressText: string
  /** A start or stop is on its way, so a second press sends nothing. */
  readonly requestPending: boolean
  /** Starts a comparison, or stops the one running. A property, so a button can take it as is. */
  readonly toggle: () => void
  /** "Show differences…" is offered: two plain files, each with a known volume. */
  readonly canShowDifferences: boolean
  /** Opens the two files in "Compare by content", the existing one on the left. The prompt stays. */
  readonly showDifferences: () => void
  /** The C, I, and V letters, each enabled exactly when its button is. */
  keyChoices(input: { isResolving: boolean; skipAllIdentical: () => void }): DecisionChoice[]
}

function isBlank(volumeId: string | null | undefined): volumeId is null | undefined | '' {
  return volumeId === null || volumeId === undefined || volumeId === ''
}

export function createConflictCompareState(input: {
  conflict: () => WriteConflictEvent
  /** Two exact sizes that differ already say the contents do. */
  sizesDiffer: () => boolean
}): ConflictCompareState {
  const bound = bindOperationSession(() => input.conflict().operationId)
  /** The engine said this clash can't be compared after all: no dead button. */
  let refusedFor = $state<number | null>(null)
  let requestPending = $state(false)

  const view = $derived.by(() => {
    const conflict = input.conflict()
    return compareViewFor({
      comparable: (conflict.comparable ?? false) && bound.current !== null && refusedFor !== conflict.conflictId,
      sizesDiffer: input.sizesDiffer(),
      conflictId: conflict.conflictId,
      status: bound.current?.conflictCompare ?? null,
    })
  })
  const canShowDifferences = $derived.by(() => {
    const conflict = input.conflict()
    return (
      (conflict.comparable ?? false) &&
      refusedFor !== conflict.conflictId &&
      !isBlank(conflict.sourceVolumeId) &&
      !isBlank(conflict.destinationVolumeId)
    )
  })
  const verdictText = $derived.by(() => {
    const key = compareVerdictKey(view)
    return key === null ? null : tString(key)
  })
  const progressText = $derived.by(() => {
    if (view.kind !== 'running') return ''
    const total = view.totalBytes
    return tString('fileOperations.transferProgress.compareProgress', {
      hasTotal: total === null ? 'no' : 'yes',
      doneText: formatByteSize(view.bytesCompared),
      totalText: total === null ? '' : formatByteSize(total),
    })
  })

  // A prompt that opens on a clash someone already started comparing (an agent
  // over MCP, or the other view before this one mounted) shows that run: the
  // events went by before this view existed, so ask where it stands.
  $effect(() => {
    const session = bound.current
    const conflict = input.conflict()
    if (session === null || !(conflict.comparable ?? false)) return
    const conflictId = conflict.conflictId
    untrack(() => {
      if (session.conflictCompare?.conflictId !== conflictId) void session.syncConflictCompare()
    })
  })

  /** Sends one request at a time; `send` gets the session and the clash on screen. */
  async function request(
    send: (session: NonNullable<typeof bound.current>, conflictId: number) => Promise<void>,
  ): Promise<void> {
    const session = bound.current
    if (session === null || requestPending) return
    requestPending = true
    try {
      await send(session, input.conflict().conflictId)
    } finally {
      requestPending = false
    }
  }

  function toggle(): void {
    if (view.kind === 'running') {
      void request(async (session, conflictId) => {
        await session.cancelConflictCompare(conflictId)
      })
      return
    }
    void request(async (session, conflictId) => {
      const outcome = await session.compareConflict(conflictId)
      // Every other answer leaves the screen as it is: a stale or missing clash is
      // being taken down by its own retraction, and a run already going is on
      // screen through the session.
      if (outcome === 'not_comparable') refusedFor = conflictId
    })
  }

  /** The existing file on the left, the new one on the right: the order the prompt lists them in. */
  function showDifferences(): void {
    const conflict = input.conflict()
    if (!canShowDifferences || isBlank(conflict.sourceVolumeId) || isBlank(conflict.destinationVolumeId)) return
    openCompareWindow(
      { path: conflict.destinationPath, volumeId: conflict.destinationVolumeId },
      { path: conflict.sourcePath, volumeId: conflict.sourceVolumeId },
    ).catch((error: unknown) => {
      log.warn('Could not open Compare by content for conflict {conflictId}: {error}', {
        conflictId: conflict.conflictId,
        error,
      })
    })
  }

  return {
    get canShowDifferences() {
      return canShowDifferences
    },
    showDifferences,
    get view() {
      return view
    },
    get verdictText() {
      return verdictText
    },
    get progressText() {
      return progressText
    },
    get requestPending() {
      return requestPending
    },
    toggle,
    keyChoices({ isResolving, skipAllIdentical }) {
      return [
        {
          key: CONFLICT_KEYS.compare,
          enabled: !isResolving && !requestPending && (view.kind === 'idle' || view.kind === 'running'),
          run: toggle,
        },
        { key: CONFLICT_KEYS.skipAllIdentical, enabled: !isResolving && view.kind === 'same', run: skipAllIdentical },
        { key: CONFLICT_KEYS.showDifferences, enabled: !isResolving && canShowDifferences, run: showDifferences },
      ]
    },
  }
}
