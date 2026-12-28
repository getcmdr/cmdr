/**
 * The drive status button's rules: every fact about a drive in, and what the button, its menu, the
 * switcher's row, and the palette say about it out. The ONE place that decides which state speaks.
 *
 * The button asks three questions in this order and shows the first answer that isn't "fine":
 *
 *  1. Can I use this drive at all? (its connection)
 *  2. Can I trust its sizes and search? (its index)
 *  3. Is it slower than it could be? (its connection, or its USB link)
 *
 * `RANKED_STATES` is that order, one state per rank, so there's never a tie; the menu lists the rest.
 *
 * Pure: no Svelte, no DOM, no clock of its own (`nowSecs` is a fact). Texts resolve through `tString`
 * here, so no surface can word a state its own way. `drive-statuses.svelte.ts` collects the facts,
 * `row-menu.ts` turns the action ids into menu rows.
 */

import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { MediaIndexVolumeState, UsbSpeed, VolumeIndexStatus } from '#lib/ipc/bindings.js'
import type { IndexRunLabel, IndexStep } from '#lib/indexing/indexing-steps.js'
import type { VolumeEnrichActivity } from '#lib/indexing/media-enrich-state.svelte.js'
import type { IconName } from '#lib/ui/icons/icon-map.js'
import { activeStep, stepKindToLabelKey } from '#lib/indexing/indexing-steps.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger, getNumberFormatter } from '#lib/intl/number-format.js'
import { formatDaysAgo } from '#lib/intl/relative-time-format.js'
import { formatUnitList } from '#lib/intl/list-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { onlineOnlyLine } from '#lib/media-index/online-only.js'
import { formatDateForDisplay } from '#lib/settings/format-utils.js'
import { describeUsbSpeed, type ConnectionState } from '../types'
import type { ReconnectStatus } from '../network/smb-reconnect-manager.svelte'
import {
  driveIndexCoalescedNote,
  driveIndexDuration,
  driveIndexMenuActions,
  driveIndexPausedTooltipKey,
  driveIndexState,
  driveIndexUnreadableNote,
  hasLastScanFacts,
  type DriveIndexMenuAction,
} from './drive-index-status'
import { imageIndexDriveCoverage, imageIndexDriveState } from './image-index-drive-state'

/** An outdated index gets its words once its last full scan is this old; until then the clock says it alone. */
export const OUTDATED_WORDS_AFTER_SECS = 7 * 24 * 3600

// ── Facts in ─────────────────────────────────────────────────────────────

/** How Cmdr reaches a volume that has a connection at all. */
export interface ConnectionFacts {
  state: ConnectionState
  /** The OS mount is the other way in (SMB), so a live session is the "direct" one of two. */
  hasOsMountFallback: boolean
  /** What the reconnect manager is doing about a dropped session, or `null` when it runs no cycle. */
  cycle: ReconnectStatus | null
  /** `false` once the person switched the direct connection off, for the share or in Settings. */
  wantsDirect: boolean
  /** `false` when nothing a person could type would sign them in (`SignInShape`'s `nothing`). */
  canSignIn: boolean
}

/** What a drive that can be indexed knows about its index. */
export interface IndexFacts {
  status: VolumeIndexStatus
  /** The master drive-indexing switch in Settings, which outranks the drive's own. */
  masterEnabled: boolean
  /** Whether the drive answers right now (`answersNow`). */
  answers: boolean
  /** What kind of run is going, or `null` when there's none or nobody said. */
  run: IndexRunLabel | null
  /** The run's checklist, empty when there's no run. */
  steps: IndexStep[]
  /** Entries found so far, `0` when unknown. */
  found: number
}

/** What a drive that can hold images knows about image search. */
export interface ImageFacts {
  /** Image search's switch in Settings. */
  enabled: boolean
  volumeState: MediaIndexVolumeState
  enrichActivity: VolumeEnrichActivity | undefined
}

/** Everything the rules read. A fact the drive doesn't have is `null`. */
export interface DriveStatusFacts {
  name: string
  connection: ConnectionFacts | null
  index: IndexFacts | null
  images: ImageFacts | null
  usbSpeed: UsbSpeed | null
  nowSecs: number
}

// ── Status out ───────────────────────────────────────────────────────────

/** Every state the button can speak for, first one first. `fine` is what's left. */
export const RANKED_STATES = [
  // 1. Can I use this drive at all?
  'keyChanged',
  'signedOut',
  'cantConnect',
  'reconnecting',
  // 2. Can I trust its sizes and search?
  'indexStopped',
  'indexPaused',
  'indexing',
  'indexOutdated',
  // 3. Is it slower than it could be?
  'slowConnection',
  'slowUsb',
  // Nothing to answer for, yet no folder sizes or search here either: the person's own choice.
  'indexOff',
] as const

/** A state worth more than the quiet glyph. */
export type SpeakingState = (typeof RANKED_STATES)[number]
/** The one state a drive is in, as far as the button goes. */
export type DriveStatusState = SpeakingState | 'fine'

/**
 * How a state looks. `quiet` is gray and wordless, `news` gray words, `outdated` gray words beside an
 * amber glyph, `waits` an amber pill, and `stopped` a red one.
 */
export type DriveStatusTone = 'quiet' | 'news' | 'outdated' | 'waits' | 'stopped'

/** The glyph a state wears: a registry icon, or the spinner for work going on right now. */
export type DriveStatusGlyph = IconName | 'spinner'

/** One thing to do about a drive, by id. `row-menu.ts::driveStatusEntry` finds the row it stands for. */
export type DriveStatusAction =
  | 'check-key'
  | 'sign-in'
  | 'retry'
  | 'connect-directly'
  | 'disconnect'
  | DriveIndexMenuAction

/** What a line of the menu is about, in the menu's fixed order. */
export type DriveFactKind = 'connection' | 'index' | 'images' | 'usb'

/** One line of the menu that only informs, and the actions under it. */
export interface DriveStatusFact {
  kind: DriveFactKind
  title: string
  value: string
  tone: 'plain' | 'waits' | 'stopped'
  /** What there is to say about it, a paragraph each. */
  notes: string[]
  /** A scan is running, so the surface shows its live checklist here. */
  showsProgress: boolean
  /** The whole line as a screen reader says it. */
  spoken: string
  actions: DriveStatusAction[]
}

/** Everything the surfaces show about one drive. */
export interface DriveStatus {
  state: DriveStatusState
  glyph: DriveStatusGlyph
  /** The words beside the glyph, or `null` for a state that stays a glyph. */
  words: string | null
  tone: DriveStatusTone
  tooltip: string
  /** The state by itself, for a switcher row whose name is said already. */
  spokenState: string
  /** The button's whole accessible name. */
  spokenName: string
  menu: DriveStatusFact[]
  /** Where the menu's cursor opens: on the fix, or on the speaking line when it has none. */
  opensOn: { fact: DriveFactKind; action: DriveStatusAction | null }
}

interface StateLook {
  fact: DriveFactKind
  glyph: DriveStatusGlyph
  tone: DriveStatusTone
  wordsKey: MessageKey
}

const LOOKS: Record<SpeakingState, StateLook> = {
  keyChanged: {
    fact: 'connection',
    glyph: 'key',
    tone: 'stopped',
    wordsKey: 'fileExplorer.driveStatus.words.keyChanged',
  },
  signedOut: { fact: 'connection', glyph: 'user', tone: 'waits', wordsKey: 'servers.hub.status.signedOut' },
  cantConnect: {
    fact: 'connection',
    glyph: 'unplug',
    tone: 'waits',
    wordsKey: 'fileExplorer.driveStatus.words.cantConnect',
  },
  reconnecting: {
    fact: 'connection',
    glyph: 'spinner',
    tone: 'news',
    wordsKey: 'fileExplorer.driveStatus.words.reconnecting',
  },
  indexStopped: {
    fact: 'index',
    glyph: 'circle-x',
    tone: 'stopped',
    wordsKey: 'fileExplorer.driveStatus.words.indexStopped',
  },
  indexPaused: {
    fact: 'index',
    glyph: 'circle-pause',
    tone: 'waits',
    wordsKey: 'fileExplorer.driveStatus.words.indexPaused',
  },
  indexing: { fact: 'index', glyph: 'spinner', tone: 'news', wordsKey: 'fileExplorer.driveStatus.words.indexing' },
  indexOutdated: {
    fact: 'index',
    glyph: 'clock',
    tone: 'outdated',
    wordsKey: 'fileExplorer.driveStatus.words.indexOutdated',
  },
  slowConnection: {
    fact: 'connection',
    glyph: 'gauge',
    tone: 'news',
    wordsKey: 'fileExplorer.driveStatus.words.slowConnection',
  },
  slowUsb: { fact: 'usb', glyph: 'gauge', tone: 'news', wordsKey: 'fileExplorer.driveStatus.words.slowUsb' },
  indexOff: {
    fact: 'index',
    glyph: 'search-slash',
    tone: 'quiet',
    wordsKey: 'fileExplorer.driveStatus.words.indexOff',
  },
}

/** The actions that put a state right, so the menu may open on one. ❌ Never "Turn off", "Stop", or "Forget". */
const FIXES: ReadonlySet<DriveStatusAction> = new Set<DriveStatusAction>([
  'check-key',
  'sign-in',
  'retry',
  'connect-directly',
  'rescan',
  'enable',
])

/** What one fact contributes: its line, and the state it puts forward, if any. */
interface Reading {
  fact: DriveStatusFact
  state: SpeakingState | null
}

/** The drive's status, or `null` for a place with nothing to say (the Servers list, a cloud folder). */
export function driveStatus(facts: DriveStatusFacts): DriveStatus | null {
  const readings = [
    facts.connection && readConnection(facts.connection),
    facts.index && readIndex(facts.index, facts),
    facts.images && readImages(facts.images),
    facts.usbSpeed && readUsb(facts.usbSpeed),
  ].filter((reading) => reading !== null)
  if (readings.length === 0) return null

  const menu = readings.map((reading) => reading.fact)
  const states = RANKED_STATES.filter((state) => readings.some((reading) => reading.state === state))
  const speaking = states.at(0)
  if (speaking === undefined) return quietStatus(facts.name, menu)

  const look = LOOKS[speaking]
  const fact = menu.find((line) => line.kind === look.fact) ?? menu[0]
  const words = tString(look.wordsKey)
  const spokenState = withoutEllipsis(words)
  const firstAction = fact.actions.at(0)
  return {
    state: speaking,
    glyph: look.glyph,
    words: showsWords(speaking, facts) ? words : null,
    tone: look.tone,
    tooltip: speaking === 'indexOff' ? offTooltip(facts.index) : [words, ...fact.notes.slice(0, 1)].join('\n'),
    spokenState,
    // The person's own choice isn't worth a mention beside a state that speaks.
    spokenName: buttonName(
      facts.name,
      spokenState,
      states.slice(1).filter((state) => state !== 'indexOff'),
    ),
    menu,
    opensOn: { fact: fact.kind, action: firstAction !== undefined && FIXES.has(firstAction) ? firstAction : null },
  }
}

function quietStatus(name: string, menu: DriveStatusFact[]): DriveStatus {
  const spokenState = tString('fileExplorer.driveStatus.words.fine')
  return {
    state: 'fine',
    glyph: 'info',
    words: null,
    tone: 'quiet',
    tooltip: tString('fileExplorer.driveStatus.fineTooltip'),
    spokenState,
    spokenName: buttonName(name, spokenState, []),
    menu,
    opensOn: { fact: menu[0].kind, action: null },
  }
}

function showsWords(state: SpeakingState, { index, nowSecs }: DriveStatusFacts): boolean {
  if (state === 'indexOff') return false
  if (state !== 'indexOutdated') return true
  const scannedAt = index?.status.scanCompletedAt ?? null
  return scannedAt !== null && nowSecs - scannedAt >= OUTDATED_WORDS_AFTER_SECS
}

function buttonName(name: string, state: string, others: SpeakingState[]): string {
  if (others.length === 0) return tString('fileExplorer.driveStatus.buttonName', { name, state })
  return tString('fileExplorer.driveStatus.buttonNameAlso', {
    name,
    state,
    others: formatUnitList(others.map((other) => withoutEllipsis(tString(LOOKS[other].wordsKey)))),
  })
}

/** "Indexing…" said aloud: the ellipsis is for the eye (`⋯` is the Traditional Chinese one). */
function withoutEllipsis(text: string): string {
  return text.replace(/\s*[…⋯]+$/u, '')
}

type FactParts = Omit<DriveStatusFact, 'spoken' | 'tone' | 'showsProgress'> &
  Partial<Pick<DriveStatusFact, 'tone' | 'showsProgress'>> & {
    /** What only a screen reader needs, since the surface draws it (the checklist). */
    spokenExtra?: string[]
  }

function line({ spokenExtra = [], tone = 'plain', showsProgress = false, ...parts }: FactParts): DriveStatusFact {
  const said = [`${parts.title}: ${withoutEllipsis(parts.value)}`, ...spokenExtra, ...parts.notes]
  return { ...parts, tone, showsProgress, spoken: said.map(asSentence).join(' ') }
}

/** Ends a fragment with a period, which is what makes a screen reader pause after it. */
function asSentence(text: string): string {
  return /[.。!?…⋯]$/u.test(text) ? text : `${text}.`
}

// ── Connection ───────────────────────────────────────────────────────────

/** What a connection comes down to once the reconnect cycle's own answer is counted in. */
type ConnectionKind =
  | 'direct'
  | 'connected'
  | 'throughSystem'
  | 'reconnecting'
  | 'gaveUp'
  | 'signedOut'
  | 'guestRefused'
  | 'encryptionRequired'
  | 'negotiationInvalid'
  | 'encryptionUnavailable'
  | 'keyChanged'
  | 'notConnected'
  | 'switchedOff'

/** What a stopped or running cycle makes of a dropped session. */
const CYCLE_KINDS: Record<ReconnectStatus, ConnectionKind> = {
  waiting: 'reconnecting',
  attempting: 'reconnecting',
  'gave-up': 'gaveUp',
  'needs-auth': 'signedOut',
  'needs-host-key': 'keyChanged',
  'guest-refused': 'guestRefused',
  'encryption-required': 'encryptionRequired',
  'negotiation-invalid': 'negotiationInvalid',
  'encryption-unavailable': 'encryptionUnavailable',
}

function connectionKind({ state, cycle, hasOsMountFallback }: ConnectionFacts): ConnectionKind {
  switch (state) {
    case 'direct':
      return hasOsMountFallback ? 'direct' : 'connected'
    case 'os_mount':
      return 'throughSystem'
    case 'disconnected':
      return cycle === null ? 'reconnecting' : CYCLE_KINDS[cycle]
    case 'needs_sign_in':
      return cycle === 'guest-refused' ? 'guestRefused' : 'signedOut'
    case 'needs_host_key_approval':
      return 'keyChanged'
    case 'saved':
      return 'notConnected'
    case 'switched_off':
      return 'switchedOff'
  }
}

interface ConnectionLook {
  valueKey: MessageKey
  noteKey?: MessageKey
  state?: SpeakingState
  actions?: DriveStatusAction[]
}

const CONNECTION_LOOKS: Record<ConnectionKind, ConnectionLook> = {
  direct: { valueKey: 'fileExplorer.driveStatus.value.direct' },
  connected: { valueKey: 'servers.hub.status.connected' },
  throughSystem: {
    valueKey: 'fileExplorer.driveStatus.value.throughSystem',
    noteKey: 'fileExplorer.driveStatus.note.slowSystem',
    state: 'slowConnection',
    actions: ['connect-directly'],
  },
  reconnecting: {
    valueKey: 'fileExplorer.driveStatus.words.reconnecting',
    noteKey: 'fileExplorer.driveStatus.note.reconnecting',
    state: 'reconnecting',
    actions: ['retry', 'disconnect'],
  },
  gaveUp: {
    valueKey: 'fileExplorer.driveStatus.words.cantConnect',
    noteKey: 'fileExplorer.driveStatus.note.gaveUp',
    state: 'cantConnect',
    actions: ['retry', 'disconnect'],
  },
  signedOut: {
    valueKey: 'servers.hub.status.signedOut',
    noteKey: 'fileExplorer.driveStatus.note.signedOut',
    state: 'signedOut',
    actions: ['sign-in', 'disconnect'],
  },
  guestRefused: {
    valueKey: 'fileExplorer.driveStatus.words.cantConnect',
    noteKey: 'servers.paneState.guestSessionRefusedHint',
    state: 'cantConnect',
    actions: ['sign-in', 'disconnect'],
  },
  // The server answers these the same way until it or a setting changes, so there's no retry to offer.
  encryptionRequired: {
    valueKey: 'fileExplorer.driveStatus.words.cantConnect',
    noteKey: 'servers.paneState.encryptionRequired',
    state: 'cantConnect',
    actions: ['disconnect'],
  },
  negotiationInvalid: {
    valueKey: 'fileExplorer.driveStatus.words.cantConnect',
    noteKey: 'servers.paneState.negotiationInvalid',
    state: 'cantConnect',
    actions: ['disconnect'],
  },
  encryptionUnavailable: {
    valueKey: 'fileExplorer.driveStatus.words.cantConnect',
    noteKey: 'servers.paneState.encryptionUnavailable',
    state: 'cantConnect',
    actions: ['disconnect'],
  },
  keyChanged: {
    valueKey: 'fileExplorer.driveStatus.words.keyChanged',
    noteKey: 'fileExplorer.driveStatus.note.keyChanged',
    state: 'keyChanged',
    actions: ['check-key', 'disconnect'],
  },
  notConnected: {
    valueKey: 'servers.hub.status.notConnected',
    noteKey: 'fileExplorer.driveStatus.note.saved',
  },
  switchedOff: {
    valueKey: 'servers.hub.status.notConnected',
    noteKey: 'fileExplorer.driveStatus.note.directOff',
  },
}

function readConnection(facts: ConnectionFacts): Reading {
  const kind = connectionKind(facts)
  const look = CONNECTION_LOOKS[kind]
  // The slower way in, by choice: said in the menu, and never the button's business.
  const byChoice = kind === 'throughSystem' && !facts.wantsDirect
  const nothingToType = kind === 'signedOut' && !facts.canSignIn
  const state = byChoice ? null : (look.state ?? null)
  const noteKey = byChoice
    ? 'fileExplorer.driveStatus.note.directOff'
    : nothingToType
      ? 'servers.paneState.signedOutNothingToAsk'
      : look.noteKey
  const actions = look.actions ?? []
  return {
    state,
    fact: line({
      kind: 'connection',
      title: tString('fileExplorer.driveStatus.fact.connection'),
      value: tString(look.valueKey),
      tone: toneOf(state),
      notes: noteKey === undefined ? [] : [tString(noteKey)],
      actions: nothingToType ? actions.filter((action) => action !== 'sign-in') : actions,
    }),
  }
}

/** The color a menu line's value takes: only a state that waits for the person, or has stopped, gets one. */
function toneOf(state: SpeakingState | null): DriveStatusFact['tone'] {
  const tone = state === null ? 'quiet' : LOOKS[state].tone
  return tone === 'waits' || tone === 'stopped' ? tone : 'plain'
}

// ── Index ────────────────────────────────────────────────────────────────

function readIndex(facts: IndexFacts, { name, nowSecs }: DriveStatusFacts): Reading {
  const { status, masterEnabled, answers } = facts
  const badge = driveIndexState(status)
  const actions = driveIndexMenuActions(badge, masterEnabled, answers)
  const shared = { kind: 'index', title: tString('fileExplorer.driveStatus.fact.index'), actions } as const

  // The master switch is the honest headline whenever it's off: nothing indexes, whatever the drive chose.
  if (!masterEnabled || badge === 'disabled') {
    const note = !masterEnabled
      ? tString('fileExplorer.navigation.driveIndex.menuIndexingOffNote')
      : answers
        ? tString('fileExplorer.driveStatus.note.indexOff')
        : tString('fileExplorer.navigation.driveIndex.refusedDisconnected', { name })
    return {
      state: 'indexOff',
      fact: line({
        ...shared,
        value: tString('fileExplorer.driveStatus.value.off'),
        notes: [note, ...lastIndexed(status)],
      }),
    }
  }

  const footnotes = [...coalescedNotes(status, nowSecs), ...unreadableNotes(status)]
  switch (badge) {
    case 'failed':
      return {
        state: 'indexStopped',
        fact: line({
          ...shared,
          value: tString('fileExplorer.driveStatus.value.stopped'),
          tone: 'stopped',
          notes: [tString('fileExplorer.driveStatus.note.indexStopped'), ...lastIndexed(status)],
        }),
      }
    case 'paused':
      return {
        state: 'indexPaused',
        fact: line({
          ...shared,
          value: tString('fileExplorer.driveStatus.value.paused'),
          tone: 'waits',
          notes: [tString(driveIndexPausedTooltipKey(status)), ...lastIndexed(status)],
        }),
      }
    case 'scanning':
      return readScan(facts, shared, footnotes)
    case 'stale':
      return {
        state: 'indexOutdated',
        fact: line({
          ...shared,
          value: tString(
            isLongOutdated(status, nowSecs)
              ? 'fileExplorer.driveStatus.value.outdated'
              : 'fileExplorer.driveStatus.value.behind',
          ),
          notes: [staleNote(status, nowSecs), ...lastIndexed(status), ...footnotes],
        }),
      }
    case 'fresh':
      return {
        state: null,
        fact: line({
          ...shared,
          value: tString('fileExplorer.driveStatus.value.upToDate'),
          notes: [...lastIndexed(status), ...footnotes],
        }),
      }
  }
}

function readScan(
  { run, steps, found }: IndexFacts,
  shared: Pick<DriveStatusFact, 'title' | 'actions'> & { kind: 'index' },
  footnotes: string[],
): Reading {
  // A check for changes leaves every size on screen, so nothing changes for the person: menu only.
  const quiet = run === 'changeCheck' || run === 'update'
  // The checklist's own line under "Find files" says this already, so the menu doesn't say it twice.
  const checkingNote = tString('fileExplorer.driveStatus.note.checking')
  const saidByChecklist = run === 'changeCheck' && activeStep(steps)?.kind === 'findFiles'
  const checklist = steps.map(
    (step) => `${tString(stepKindToLabelKey[step.kind])}, ${tString(STEP_STATUS_KEYS[step.status])}`,
  )
  const count = found > 0 ? [tString('indexing.summary.found', { countText: formatInteger(found) })] : []
  return {
    state: quiet ? null : 'indexing',
    fact: line({
      ...shared,
      value: tString(quiet ? 'indexing.run.changeCheck' : 'fileExplorer.driveStatus.words.indexing'),
      showsProgress: true,
      spokenExtra: [...checklist, ...count, ...(saidByChecklist ? [checkingNote] : [])],
      notes: [
        ...(saidByChecklist ? [] : [quiet ? checkingNote : tString('fileExplorer.driveStatus.note.indexing')]),
        ...footnotes,
      ],
    }),
  }
}

const STEP_STATUS_KEYS: Record<IndexStep['status'], MessageKey> = {
  done: 'indexing.step.statusDone',
  active: 'indexing.step.statusActive',
  pending: 'indexing.step.statusPending',
}

function isLongOutdated(status: VolumeIndexStatus, nowSecs: number): boolean {
  return status.scanCompletedAt !== null && nowSecs - status.scanCompletedAt >= OUTDATED_WORDS_AFTER_SECS
}

/** How old the last full scan is, and what that means here. */
function staleNote(status: VolumeIndexStatus, nowSecs: number): string {
  const age = status.scanCompletedAt === null ? undefined : formatDaysAgo(status.scanCompletedAt, nowSecs)
  // Nothing watches a phone over ADB, so its index is behind while it's plugged in, and a
  // disconnect is the wrong thing to blame.
  const meaning = !status.liveWatch
    ? 'fileExplorer.driveStatus.note.phoneUnwatched'
    : isLongOutdated(status, nowSecs)
      ? 'fileExplorer.driveStatus.note.outdated'
      : 'fileExplorer.driveStatus.note.behind'
  return joinSentences([
    ...(age === undefined ? [] : [tString('fileExplorer.driveStatus.note.lastFullScan', { age })]),
    tString(meaning),
  ])
}

/** "Last indexed 2026-12-27, took 3 min, 12 s.", where a scan ever finished. ISO dates everywhere. */
function lastIndexed(status: VolumeIndexStatus): string[] {
  const duration = driveIndexDuration(status.scanDurationMs)
  if (!hasLastScanFacts(status) || duration === null) return []
  const date = formatDateForDisplay(status.scanCompletedAt ?? undefined, 'iso', '').text.split(' ')[0]
  return [
    tString('fileExplorer.driveStatus.note.lastIndexed', { date, duration: tString(duration.key, duration.params) }),
  ]
}

/** "macOS lost track of changes N times". A note, ❌ never a state: once-a-day checking is by design. */
function coalescedNotes(status: VolumeIndexStatus, nowSecs: number): string[] {
  const note = driveIndexCoalescedNote(status, nowSecs)
  if (note === null) return []
  // Counts ride as preformatted `*Text` params; the raw integers only pick the plural branches.
  const params: Record<string, string | number> = { count: note.count, countText: formatInteger(note.count) }
  if (note.hours !== null) Object.assign(params, { hours: note.hours, hoursText: formatInteger(note.hours) })
  if (note.remaining !== null) {
    Object.assign(params, { remaining: note.remaining, remainingText: formatInteger(note.remaining) })
  }
  return [tString(note.key, params)]
}

/** The "done, with holes" footnote: search's coverage note is otherwise the only place it's said. */
function unreadableNotes(status: VolumeIndexStatus): string[] {
  const note = driveIndexUnreadableNote(status)
  return note === null ? [] : [tString(note.key, { count: note.count, countText: formatInteger(note.count) })]
}

function offTooltip(index: IndexFacts | null): string {
  return tString(
    index?.masterEnabled === false
      ? 'fileExplorer.navigation.driveIndex.tooltipIndexingOff'
      : 'fileExplorer.navigation.driveIndex.tooltipDisabled',
  )
}

// ── Image search and USB ─────────────────────────────────────────────────

/** Never the button's business: it runs for hours and nothing waits for it. `null` on a drive with no images. */
function readImages({ enabled, volumeState, enrichActivity }: ImageFacts): Reading | null {
  if (volumeState.qualifyingCount === null || volumeState.qualifyingCount === 0) return null
  const state = imageIndexDriveState({ enabled, volumeState, enrichActivity })
  const coverage = imageIndexDriveCoverage(volumeState)
  const reading = (value: string, notes: string[]): Reading => ({
    state: null,
    fact: line({ kind: 'images', title: tString('fileExplorer.driveStatus.fact.images'), value, notes, actions: [] }),
  })
  if (state === 'off' || coverage === null) return reading(tString('fileExplorer.driveStatus.value.off'), [])
  const onlineOnly = onlineOnlyLine(coverage.onlineOnly, tString)
  const counts = { total: coverage.total, totalText: formatInteger(coverage.total) }
  if (state === 'done' && onlineOnly === null) {
    return reading(tString('fileExplorer.imageIndex.folder.allIndexed', counts), [])
  }
  const done = tString('fileExplorer.imageIndex.folder.someIndexed', {
    ...counts,
    doneText: formatInteger(coverage.done),
  })
  return reading(done, onlineOnly === null ? [] : [onlineOnly])
}

function readUsb(speed: UsbSpeed): Reading {
  const { label, maxMBps } = describeUsbSpeed(speed)
  const fractionDigits = maxMBps >= 10 ? 0 : 1
  const mbps = getNumberFormatter({
    minimumFractionDigits: fractionDigits,
    maximumFractionDigits: fractionDigits,
  }).format(maxMBps)
  // No phone is this slow by itself, so it's the cable or the port. USB 2.0 is all many phones can do.
  const slow = speed === 'low' || speed === 'full'
  return {
    state: slow ? 'slowUsb' : null,
    fact: line({
      kind: 'usb',
      title: 'USB',
      value: tString('fileExplorer.driveStatus.value.usb', { label, mbps }),
      notes: [
        ...(slow ? [tString('fileExplorer.driveStatus.note.usbSlow')] : []),
        tString('fileExplorer.driveStatus.note.usbNegotiated'),
      ],
      actions: [],
    }),
  }
}
