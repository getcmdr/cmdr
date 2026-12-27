/**
 * One operation, watched. A session binds to an `operationId`, reads the window's
 * event fan-out, and exposes what that operation IS right now: its lifecycle
 * status, its phase, its counts, its rates, its smoothed ETA, and how it ended.
 *
 * It does not know whether anything is rendering it. Zero views is an ordinary
 * state (that is what "backgrounded" means), and two views of one operation share
 * one session, which is what keeps "one operation, one truth" structural rather
 * than remembered: the ETA smoother and the scan-rate estimator are both
 * STATEFUL, so a second one started at a different moment disagrees with the
 * first for as long as it takes to converge. See `DETAILS.md`.
 *
 * It also holds the commands: pause, resume, cancel, rollback, and answering a
 * clash all go through the session, so the operation never has to care which
 * surface pressed the button and every other surface watching it sees that the
 * button was pressed. Their guards and their IPC live in
 * `operation-session-commands.svelte.ts`.
 *
 * ## No `$derived` in here
 *
 * Every field is `$state`, read through a getter. A session outlives the view
 * that first asked for it (that is the whole point), and a `$derived` created
 * while a component is initialising belongs to that component's reactive scope,
 * so it would be torn down when the view unmounts while the session lived on.
 * Composed values are built in the getter instead; consumers wrap them in their
 * own `$derived`, in their own scope, where the ownership is correct.
 */

import {
  listOperations,
  type OperationSnapshot,
  type TransferActivity,
  type WriteProgressEvent,
} from '#lib/tauri-commands/index.js'
import type {
  WriteCancelledEvent,
  WriteCompleteEvent,
  WriteConflictEvent,
  WriteErrorEvent,
} from '#lib/tauri-commands/index.js'
import type { WriteOperationPhase } from '#lib/file-explorer/types.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { createEtaSmoother, transferReadout, type TransferReadout } from '../progress-readout'
import { ScanThroughput } from '../scan-throughput'
import type { BytesPerSecond, Seconds } from '#lib/units/index.js'
import type { ConflictResolution } from '#lib/file-explorer/types.js'
import { createSpeedFreshness } from './speed-freshness'
import type { OperationDelivery, OperationEventFanout } from './operation-event-fanout'
import { createOperationSessionCommands, type OperationSessionCommands } from './operation-session-commands.svelte'
import { createConflictCompareState, type ConflictCompareStatus } from './operation-session-compare.svelte'
import type { ConflictId, ConflictResolutionOutcome } from '#lib/tauri-commands/index.js'

const log = getAppLogger('operationSession')

/** How an operation ended, as the session learned it.
 *
 *  `gone` is the seeding miss case: the window asked `list_operations()` for an
 *  operation nobody had told it anything about, and the registry didn't have it.
 *  A terminal operation leaves the snapshot entirely, so "already over" is the
 *  only honest reading, and it beats sitting empty forever. */
export type OperationOutcome =
  | { kind: 'complete'; event: WriteCompleteEvent }
  | { kind: 'error'; event: WriteErrorEvent }
  | { kind: 'cancelled'; event: WriteCancelledEvent }
  | { kind: 'gone' }

/** How long a seed miss waits for the operation to say anything before it
 *  resolves as `gone`. Covers delivery lag between Tauri's command and event
 *  channels only: the backend emits a terminal event before it drops the
 *  record. Same reasoning and size as the progress dialog's
 *  `SETTLED_WITHOUT_ENDING_GRACE_MS`. */
const SEED_MISS_GRACE_MS = 1_000

/** How long the line about files in use stays up after a tick stops saying it. An
 *  undo meeting one busy file after another waits for each, with a try in between,
 *  and the line would blink at every one. Longer than a try on a slow server, and
 *  too short to read as news once the last file is free. */
const IN_USE_GAP_MS = 400

/** What the scanning phase says about itself. Zeroes outside a scan. */
export interface ScanReadout {
  filesFound: number
  dirsFound: number
  bytesFound: number
  currentDir: string | null
  /** Frontend-computed, because the backend emits no rate while scanning. */
  filesPerSecond: number | null
  bytesPerSecond: number | null
  /** The index's count of the files this walk will find, or `null` when the
   *  index doesn't cover every source. A denominator for `scanFileTotal`, ❌
   *  never a `filesTotal`: those mean what the scan concluded. */
  expectedFilesTotal: number | null
  /** The dialog counted these files before, and `expectedFilesTotal` is what it found. */
  countedBefore: boolean
}

/** The speed and time left that were on screen as they went away, for a view to
 *  fade out in place. `null` for one that wasn't showing. */
export interface FadedNumbers {
  bytesPerSecond: BytesPerSecond | null
  filesPerSecond: number | null
  etaSeconds: Seconds | null
}

export interface OperationSession extends OperationSessionCommands {
  readonly operationId: string
  /** The operation's row in the registry snapshot, or `null` until one arrives.
   *  Holds its LAST known row after the operation leaves the snapshot. */
  readonly snapshot: OperationSnapshot | null
  /** The lifecycle status: `queued` / `running` / `paused` / … . The
   *  bar-is-moving truth, and the only one every surface reads. */
  readonly status: OperationSnapshot['status'] | null
  /** The latest `write-progress` tick, or `null` before the first one. */
  readonly progress: WriteProgressEvent | null
  /** What the operation waits on, to DISPLAY: the latest tick's, except that the
   *  word on a file in use stays up through a gap of {@link IN_USE_GAP_MS}. */
  readonly activityDisplay: TransferActivity | null
  /** What the operation is doing: `scanning` while it counts, then the write
   *  phases. `null` before the first tick. */
  readonly phase: WriteOperationPhase | null
  /** The latest tick's numbers, branded. `null` before the first tick. */
  readonly readout: TransferReadout | null
  /** The speed to DISPLAY: the backend's byte rate, or `null` while a person is
   *  deciding something (a pause, an unanswered clash), a dropped server is on
   *  its way back, or nothing has moved for a while ({@link fadedNumbers}), where
   *  the last measured rate describes a transfer that has stopped. Every view
   *  renders this, never `progress.bytesPerSecond`. */
  readonly bytesPerSecondDisplay: BytesPerSecond | null
  /** The file rate to DISPLAY, on the same terms as
   *  {@link bytesPerSecondDisplay}. */
  readonly filesPerSecondDisplay: number | null
  /** The ETA to DISPLAY: the backend's, through this session's smoother. Every
   *  view of this operation renders this, never `progress.etaSeconds`. Unlike
   *  the two rates it SURVIVES a pause and a clash — how much longer this will
   *  take is exactly what someone deciding wants to know, and the backend keeps
   *  it honest by leaving their thinking time out of the rate window. Once the
   *  wait is over it goes until it's fresh, with the rates. */
  readonly etaSecondsDisplay: Seconds | null
  /** Set while the three numbers above are away because the operation stands
   *  still, or hasn't moved long enough since to be measured afresh
   *  (`speed-freshness.ts`): what a view fades out in place. ❌ Never read as the
   *  operation's speed. */
  readonly fadedNumbers: FadedNumbers | null
  readonly scan: ScanReadout
  /** The operation has stopped on a clash nobody has answered yet — a thing to
   *  DO, unlike the pause the lifecycle status already names. For a surface
   *  saying "this one needs you"; the numbers above hide themselves off the
   *  same fact, so no two views can word one wait differently. */
  readonly awaitingAnswer: boolean
  /** The conflict the operation is parked on, if any. Cleared once the backend
   *  has ruled on it, whichever surface asked, and once the operation has ended:
   *  a cancel takes a parked clash away with no retraction of its own. */
  readonly conflict: WriteConflictEvent | null
  /** Where the engine's comparison of a clash's two files stands. It NAMES its
   *  clash, which may be one already answered: show it only for the clash on screen. */
  readonly conflictCompare: ConflictCompareStatus | null
  /** Compares the clash's files again after an unreadable verdict. `true` when it started. */
  retryConflictCompare: (conflictId: ConflictId) => Promise<boolean>
  /** How it ended, or `null` while it's live. Write-once. */
  readonly outcome: OperationOutcome | null
  /** Whether the operation is over. Comes from the terminal EVENTS (or the
   *  seeding miss case), never from leaving the snapshot: "removed" is what a
   *  completed, a cancelled, and a never-existed operation all look like. */
  readonly settled: boolean
  /** Whether `write-settled` has landed: the backend task is fully torn down.
   *  Separate from {@link settled}, which is about the outcome. */
  readonly settleEventReceived: boolean
  /** The registry published a snapshot without this operation, having carried it
   *  in an earlier one. Membership, not an outcome: it says the backend has let
   *  the operation go, never HOW it ended, so a surface that reports an ending
   *  reads {@link settled} and a surface that only offers CONTROLS reads this.
   *
   *  It exists for the operation-log reversal, which emits progress but no
   *  terminal event of its own: leaving the registry is the only word its end
   *  ever gets, and without this its Pause and Cancel stay live and do nothing.
   *  ❌ Never fold it into `settled`: the two arrive on different Tauri channels,
   *  so a removal can beat the `write-complete` it followed, and an outcome is
   *  write-once. */
  readonly leftRegistry: boolean
  /** Detach from the fan-out and stop updating. The registry calls this when
   *  the last view releases the operation. */
  dispose: () => void
}

export function createOperationSession(operationId: string, fanout: OperationEventFanout): OperationSession {
  let snapshot = $state.raw<OperationSnapshot | null>(null)
  let scanExpectedFilesTotal = $state.raw<number | null>(null)
  let scanCountedBefore = $state.raw(false)
  let progress = $state.raw<WriteProgressEvent | null>(null)
  let activityDisplay = $state.raw<TransferActivity | null>(null)
  let readout = $state.raw<TransferReadout | null>(null)
  let etaSecondsDisplay = $state.raw<Seconds | null>(null)
  let fadedNumbers = $state.raw<FadedNumbers | null>(null)
  let conflict = $state.raw<WriteConflictEvent | null>(null)
  let outcome = $state.raw<OperationOutcome | null>(null)
  let settleEventReceived = $state(false)
  let leftRegistry = $state(false)

  let scanFilesFound = $state(0)
  let scanDirsFound = $state(0)
  let scanBytesFound = $state(0)
  let scanCurrentDir = $state.raw<string | null>(null)
  let scanFilesPerSecond = $state.raw<number | null>(null)
  let scanBytesPerSecond = $state.raw<number | null>(null)

  // Both are stateful estimators, and both are why two views must share one
  // session: fed the same samples from different starting points, they disagree.
  const etaSmoother = createEtaSmoother()
  const scanThroughput = new ScanThroughput()

  /** The numbers on screen after the last thing heard, which is what a standstill fades out. */
  let onScreen: FadedNumbers = { bytesPerSecond: null, filesPerSecond: null, etaSeconds: null }
  const freshness = createSpeedFreshness((fresh) => {
    fadedNumbers = fresh ? null : onScreen
    // What the smoother holds was measured across the wait.
    etaSmoother.reset()
    etaSecondsDisplay = null
  })

  /** Whether the operation itself said anything since the seed last looked: a sign of life. */
  let spoke = false
  /** Whether a registry snapshot came without the operation since the seed was asked for. */
  let absent = false
  /** Both read through a call: straight-line type narrowing can't see a callback set them across an `await`. */
  function spokeSince(): boolean {
    return spoke
  }
  function absentSince(): boolean {
    return absent
  }
  let disposed = false
  /** Pending `gone` after a seed miss. See {@link SEED_MISS_GRACE_MS}. */
  let seedMissTimer: ReturnType<typeof setTimeout> | null = null

  /** Pending end of the line about files in use. See {@link IN_USE_GAP_MS}. */
  let inUseGapTimer: ReturnType<typeof setTimeout> | null = null

  function showActivity(activity: TransferActivity | null): void {
    const waitedOnFile = activityDisplay?.waitingOn === 'inUse'
    // Any other wait is news of its own (a pause, a dropped volume), so it shows at once.
    const nothingToSay = activity === null || activity.waitingOn === 'moving'
    if (waitedOnFile && nothingToSay) {
      inUseGapTimer ??= setTimeout(() => {
        endInUseGap()
        activityDisplay = progress?.activity ?? null
      }, IN_USE_GAP_MS)
      return
    }
    endInUseGap()
    activityDisplay = activity
  }

  function endInUseGap(): void {
    if (inUseGapTimer !== null) clearTimeout(inUseGapTimer)
    inUseGapTimer = null
  }

  /** Takes the line about files in use down at once: the operation was paused, or it's
   *  over. The registry's word, since neither has to bring a tick of its own. */
  function dropInUseLine(): void {
    endInUseGap()
    if (activityDisplay?.waitingOn === 'inUse') activityDisplay = null
  }

  /** Whether the attach said where the operation stands: its registry row, or how
   *  it ended. ❗ A buffered tick says neither. A rollback emits no terminal event,
   *  so for one that was over before anybody claimed it, the tick is all there is.
   *  A call rather than inline, because the attach below sets these from inside a
   *  callback and straight-line type narrowing can't see that. */
  function knowsWhereItStands(): boolean {
    return snapshot !== null || outcome !== null || settleEventReceived
  }

  function applyProgress(event: WriteProgressEvent): void {
    // A phase change resets the backend's own estimator, so the displayed
    // number re-warms with it instead of dragging the last phase's value along.
    if (progress !== null && event.phase !== progress.phase) {
      etaSmoother.reset()
      etaSecondsDisplay = null
      freshness.restart()
      if (progress.phase === 'scanning') {
        scanThroughput.reset()
        scanFilesPerSecond = null
        scanBytesPerSecond = null
      }
    }

    progress = event
    showActivity(event.activity ?? null)
    const branded = transferReadout(event)
    readout = branded
    freshness.setHeld(standingStill())
    if (event.phase !== 'scanning') {
      freshness.tick({
        bytesDone: event.bytesDone,
        filesDone: event.filesDone,
        stillForSeconds: event.activity?.stillForSeconds ?? 0,
      })
    }
    if (freshness.fresh) etaSecondsDisplay = etaSmoother.push(branded.etaSeconds)

    if (event.phase === 'scanning') {
      scanFilesFound = event.filesDone
      scanDirsFound = event.dirsDone ?? 0
      scanBytesFound = event.bytesDone
      scanCurrentDir = event.currentDir ?? null
      scanExpectedFilesTotal = event.expectedFilesTotal ?? null
      scanCountedBefore = event.countedBefore ?? false
      if (awaitingServer()) {
        // The time a dropped server is away is no scanning time: the rates start over once it's back.
        scanThroughput.reset()
        scanFilesPerSecond = null
        scanBytesPerSecond = null
        return
      }
      const rates = scanThroughput.push({
        timestampMs: Date.now(),
        files: event.filesDone,
        bytes: event.bytesDone,
      })
      scanFilesPerSecond = rates.filesPerSecond
      scanBytesPerSecond = rates.bytesPerSecond
    }
  }

  /** Whether the operation is standing still because a PERSON is deciding
   *  something: they paused it, or they haven't answered its clash yet.
   *
   *  A parked operation emits no further ticks, so the last speed it measured
   *  sits there describing a transfer that has stopped, and "4.1 MB/s" over a
   *  frozen copy is a number nobody can stand behind. The ETA is a different
   *  claim and stays: the backend excludes human-wait time from the rate window
   *  (`crates/cmdr-operations/src/human_wait.rs`), so "58s left" is still what remains
   *  once the person is done, which is exactly what they want to know while
   *  deciding.
   *
   *  Two signals, because two shapes of operation report differently: the
   *  lifecycle STATUS carries the pause, and the backend's own wait
   *  classification carries the clash (an operation parked on one is still
   *  `running`). Both are known-facts tests, so a session
   *  that hasn't heard anything yet says "not waiting" and its first frames
   *  render normally rather than blanking a running transfer. */
  function awaitingHuman(): boolean {
    return snapshot?.status === 'paused' || awaitingAnswer()
  }

  /** Whether a server that dropped is on its way back. A SLOW device isn't this: its waits are
   *  part of the transfer. */
  function awaitingServer(): boolean {
    return progress?.activity?.waitingOn === 'reconnecting'
  }

  /** Whether nothing can move right now: a person is deciding, or a dropped server is awaited.
   *  Canceling such a wait sends no further tick, so an ended operation still has no speed. */
  function standingStill(): boolean {
    return awaitingHuman() || awaitingServer()
  }

  /** Whether there's an honest speed to show at all. */
  function showsRates(): boolean {
    return fadedNumbers === null && !standingStill()
  }

  function bytesPerSecondDisplay(): BytesPerSecond | null {
    return showsRates() ? (readout?.bytesPerSecond ?? null) : null
  }

  function filesPerSecondDisplay(): number | null {
    return showsRates() ? (progress?.filesPerSecond ?? null) : null
  }

  /** The narrower half of `awaitingHuman`: the operation is parked on a clash
   *  (or another question: Locked items, an archive Cmdr couldn't open) nobody
   *  has answered yet, which is a thing to DO rather than a thing that
   *  was done. A pause is the other half, and the lifecycle status already
   *  names that one, so a view wanting to say "this one needs you" wants this. */
  function awaitingAnswer(): boolean {
    return outcome === null && progress?.activity?.waitingOn === 'conflict'
  }

  /** First outcome wins: a cancel that races a completion must not flip the
   *  answer under a view that already rendered it. */
  function settle(next: OperationOutcome): void {
    if (outcome !== null) return
    outcome = next
    // An ended operation waits for nothing.
    endInUseGap()
    activityDisplay = null
    freshness.stop()
  }

  /**
   * A registry row. ❗ A retained failure row IS an ending, and may be the only one
   * this session ever hears: the buffered `write-error` goes to whichever view
   * claims the id first, and a fresh session after that one let go gets only the
   * row. Without this, a move that failed before its start command returned left
   * its progress dialog spinning forever. The event, when it comes, loses to this
   * (first outcome wins) and says the same.
   */
  function applySnapshot(row: OperationSnapshot): void {
    snapshot = row
    leftRegistry = false
    if (row.status === 'paused') dropInUseLine()
    if (row.status === 'failed' && row.error) {
      settle({
        kind: 'error',
        event: { operationId, operationType: row.operationType, error: row.error, progressAtStop: null },
      })
    }
    freshness.setHeld(standingStill())
  }

  /**
   * Somebody answered a clash: this window, another window, or an agent over
   * MCP. Only the clash it NAMES goes — the operation raises its next one the
   * moment it takes an answer, and dropping "whatever we're holding" would throw
   * away a live question and park the transfer with nothing on screen.
   */
  function dropAnswered(conflictId: ConflictId): void {
    if (conflict?.conflictId === conflictId) conflict = null
  }

  function apply(delivery: OperationDelivery): void {
    if (disposed) return
    if (delivery.kind === 'absent') absent = true
    else spoke = true
    switch (delivery.kind) {
      case 'snapshot':
        applySnapshot(delivery.snapshot)
        break
      case 'absent':
        // Only a session that has HELD a row can read an absence as "it left".
        // Before that, absence is the ordinary state of an operation this window
        // has not been told about yet.
        if (snapshot !== null) {
          leftRegistry = true
          dropInUseLine()
        }
        break
      case 'progress':
        applyProgress(delivery.event)
        break
      case 'complete':
        settle({ kind: 'complete', event: delivery.event })
        break
      case 'error':
        settle({ kind: 'error', event: delivery.event })
        break
      case 'cancelled':
        settle({ kind: 'cancelled', event: delivery.event })
        break
      case 'settled':
        settleEventReceived = true
        break
      case 'conflict':
        conflict = delivery.event
        break
      case 'conflictResolved':
        dropAnswered(delivery.event.conflictId)
        break
      case 'compareProgress':
        compare.applyProgress(delivery.event)
        break
      case 'compared':
        compare.applyCompared(delivery.event)
        break
    }
    onScreen = {
      bytesPerSecond: bytesPerSecondDisplay(),
      filesPerSecond: filesPerSecondDisplay(),
      etaSeconds: etaSecondsDisplay,
    }
  }

  // The toggle steers by the lifecycle status this session already holds. ❌ Never
  // a round trip: the answer is on screen, and one asked for would arrive
  // describing a state the user may have changed while it was in flight.
  const commands = createOperationSessionCommands(operationId, () => snapshot?.status === 'paused')
  const compare = createConflictCompareState(operationId)

  // Claim, flush, and go live are ONE synchronous block. Nothing may `await`
  // between the attach and the return: an event that arrived while a promise
  // settled would be delivered out of order, and the ETA smoother is stateful.
  const attachment = fanout.attach(operationId, apply)

  /**
   * Recover an operation this window knows nothing about yet: a reload lands
   * mid-transfer, or a view adopts an operation started elsewhere.
   *
   * Deliberately fire-and-forget, and deliberately guarded. `list_operations()`
   * is an `await` away, so a row or an ending the fan-out delivers in the meantime
   * is FRESHER than the seed, and applying the seed on top would overwrite a
   * terminal event with a stale "still running". Same shape (and same guard) as
   * `createOperationsStore.init`.
   *
   * ❗ Anything else heard meanwhile settles nothing, and may be the last word this
   * session ever gets (a rollback has no terminal event), so it asks AGAIN rather
   * than stop asking: `DETAILS.md` § "Seeding, and its miss case".
   */
  async function seed(): Promise<void> {
    absent = false
    try {
      const operations = await listOperations()
      if (disposed || knowsWhereItStands()) return
      const row = operations.find((op) => op.operationId === operationId)
      if (row) {
        // The registry let it go after this answer was written, or hadn't heard of it yet before.
        if (absentSince()) {
          await seed()
          return
        }
        applySnapshot(row)
        return
      }
      // Nothing knows this operation: it ended before this window looked, or it
      // ended just now and its terminal events are still on their way. The
      // registry answers on the command channel and the events travel on the
      // event channel, so the answer can overtake the `write-cancelled` the
      // backend sent before the removal. Give them a beat before calling it over.
      log.debug('Seeding found no record for op={operationId}; resolving it as already over unless it speaks up', {
        operationId,
      })
      spoke = false
      seedMissTimer = setTimeout(() => {
        seedMissTimer = null
        if (disposed || knowsWhereItStands()) return
        // A sign of life: either a tick that was still on its way, or an operation that runs.
        // Only the registry can say which, so an operation that keeps ticking is never called over.
        if (spokeSince()) void seed()
        else settle({ kind: 'gone' })
      }, SEED_MISS_GRACE_MS)
    } catch (error) {
      // A failed seed leaves the session live and event-driven, which is the
      // safe direction: a running operation still reports itself.
      log.warn('Failed to seed session for op={operationId}: {error}', { operationId, error })
    }
  }

  // Only for an operation whose standing the attach couldn't tell. A live window's
  // fan-out already holds the latest snapshot, so every row that appears while
  // it is up is claimed with its row in hand, and asking the backend again would
  // be one IPC round trip per view for an answer we have.
  if (!knowsWhereItStands()) void seed()

  return {
    operationId,
    get snapshot(): OperationSnapshot | null {
      return snapshot
    },
    get status(): OperationSnapshot['status'] | null {
      return snapshot?.status ?? null
    },
    get progress(): WriteProgressEvent | null {
      return progress
    },
    get activityDisplay(): TransferActivity | null {
      return activityDisplay
    },
    get phase(): WriteOperationPhase | null {
      return progress?.phase ?? null
    },
    get readout(): TransferReadout | null {
      return readout
    },
    get bytesPerSecondDisplay(): BytesPerSecond | null {
      return bytesPerSecondDisplay()
    },
    get filesPerSecondDisplay(): number | null {
      return filesPerSecondDisplay()
    },
    get etaSecondsDisplay(): Seconds | null {
      return etaSecondsDisplay
    },
    get fadedNumbers(): FadedNumbers | null {
      return fadedNumbers
    },
    /** The scan's tallies, with its RATES dropped while the person is being
     *  waited on, for the reason `bytesPerSecondDisplay` drops the write's: a
     *  parked walk emits no ticks, so the last rate would sit frozen on screen
     *  describing a scan that is standing still. The tallies stay — they are
     *  what the walk has found, and that is still true while it waits. */
    get scan(): ScanReadout {
      const waiting = awaitingHuman()
      return {
        filesFound: scanFilesFound,
        dirsFound: scanDirsFound,
        bytesFound: scanBytesFound,
        currentDir: scanCurrentDir,
        filesPerSecond: waiting ? null : scanFilesPerSecond,
        bytesPerSecond: waiting ? null : scanBytesPerSecond,
        expectedFilesTotal: scanExpectedFilesTotal,
        countedBefore: scanCountedBefore,
      }
    },
    get awaitingAnswer(): boolean {
      return awaitingAnswer()
    },
    get conflict(): WriteConflictEvent | null {
      // An ended operation asks nothing. A cancel drops the parked clash without
      // answering it, so no `conflictResolved` names it; the ending is the word.
      return outcome === null ? conflict : null
    },
    get conflictCompare(): ConflictCompareStatus | null {
      return compare.status
    },
    retryConflictCompare: compare.retry,
    get outcome(): OperationOutcome | null {
      return outcome
    },
    get settled(): boolean {
      return outcome !== null
    },
    get settleEventReceived(): boolean {
      return settleEventReceived
    },
    get leftRegistry(): boolean {
      return leftRegistry
    },

    pause: commands.pause,
    resume: commands.resume,
    togglePause: commands.togglePause,
    startNow: commands.startNow,
    cancel: commands.cancel,
    rollback: commands.rollback,
    /** Answers the clash named by `conflictId` and lets go of THAT clash. Any
     *  verdict settles the question — the backend arbitrates between whoever
     *  answered — so only a call that never landed leaves the prompt up for
     *  another try.
     *
     *  Which clash is let go of is the whole point of the id. The backend raises
     *  the next one the moment it takes this answer, so a newer clash routinely
     *  lands in the slot while this call is still in the air; clearing whatever
     *  sits there on return would throw that one away, and the transfer would
     *  park forever with nothing on screen. */
    async resolveConflict(
      conflictId: ConflictId,
      resolution: ConflictResolution,
      applyToAll: boolean,
    ): Promise<ConflictResolutionOutcome | null> {
      const outcome = await commands.resolveConflict(conflictId, resolution, applyToAll)
      if (outcome !== null && conflict?.conflictId === conflictId) conflict = null
      return outcome
    },
    get pauseInFlight(): boolean {
      return commands.pauseInFlight
    },
    get cancelling(): boolean {
      return commands.cancelling
    },
    get rollingBack(): boolean {
      return commands.rollingBack
    },
    get resolvingConflict(): boolean {
      return commands.resolvingConflict
    },

    dispose(): void {
      disposed = true
      freshness.stop()
      if (seedMissTimer !== null) clearTimeout(seedMissTimer)
      endInUseGap()
      attachment.detach()
    },
  }
}
