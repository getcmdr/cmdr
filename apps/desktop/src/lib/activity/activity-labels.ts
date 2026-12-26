/**
 * What one Activity window row says, from the typed entry the backend sends
 * (`src-tauri/src/agent/activity/wire.rs`). Every word comes from a TYPED field
 * through an exhaustive switch or an ICU select, never from a string the backend
 * rendered, so a new variant is a compile error until it's worded.
 *
 * ❌ Nothing here may show file content: the entry carries none, and a row that
 * wanted some would have to invent it.
 */

import type {
  ActivityDetail,
  ActivityEntry,
  ActivityKindFilter,
  ActivitySource,
  ActivitySourceFilter,
  ActivityStore,
  ProposalStatus,
  SecurityActivity,
  TextReach,
} from '#lib/ipc/bindings.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { IconName } from '#lib/ui/icons/icon-map.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { formatConjunctionList } from '#lib/intl/list-format.js'
import { TOOL_LABEL_KEYS } from '#lib/ask-cmdr/ask-cmdr-tool-label-keys.js'
import { executionStatusLabel, operationSummary, rollbackStateLabel } from '#lib/operation-log/operation-log-labels.js'

/** How a row's status tag reads: settled and fine, waiting on someone, or stopped short. */
export type ActivityTone = 'neutral' | 'waiting' | 'stopped'

/** One row, worded. */
export interface ActivityRowView {
  icon: IconName
  title: string
  /** Who did it, or `null` when the store doesn't say. */
  source: string | null
  /** Short tags beside the title: a proposal's answer, a file change's outcome. */
  tags: { text: string; tone: ActivityTone }[]
  /** The paths it touched, as recorded (the backend keeps the first 50), and how many there were in all. */
  paths: string[]
  pathTotal: number
  /** Free lines under the title: the model's reason, where the text went, why a client was refused. */
  notes: string[]
}

/** Paths a row lists before it says "and N more". The rest are one click away (`ActivityRow`). */
export const SHOWN_PATHS = 3

/** What a row's path list shows: the paths in view, and the count it says is left over. */
export function visiblePaths(
  view: Pick<ActivityRowView, 'paths' | 'pathTotal'>,
  expanded: boolean,
): { shown: string[]; more: number; expandable: boolean } {
  const shown = expanded ? view.paths : view.paths.slice(0, SHOWN_PATHS)
  return {
    shown,
    more: Math.max(0, view.pathTotal - shown.length),
    expandable: !expanded && view.paths.length > SHOWN_PATHS,
  }
}

/** The "and N more" after a path list. */
export function morePathsLabel(more: number): string {
  return tString('activity.morePaths', { count: more, countText: formatInteger(more) })
}

/** The filter chips, in the order the window shows them. */
export const KIND_FILTERS: readonly ActivityKindFilter[] = [
  'reads',
  'memoryWrites',
  'quietWakes',
  'proposals',
  'fileChanges',
  'security',
]
export const SOURCE_FILTERS: readonly ActivitySourceFilter[] = ['askCmdr', 'outsideClients']

export function kindFilterLabel(kind: ActivityKindFilter): string {
  switch (kind) {
    case 'reads':
      return tString('activity.filter.reads')
    case 'memoryWrites':
      return tString('activity.filter.memoryWrites')
    case 'quietWakes':
      return tString('activity.filter.quietWakes')
    case 'proposals':
      return tString('activity.filter.proposals')
    case 'fileChanges':
      return tString('activity.filter.fileChanges')
    case 'security':
      return tString('activity.filter.security')
  }
}

export function sourceFilterLabel(source: ActivitySourceFilter): string {
  switch (source) {
    case 'askCmdr':
      return tString('activity.filter.askCmdr')
    case 'outsideClients':
      return tString('activity.filter.outsideClients')
  }
}

function storeName(store: ActivityStore): string {
  switch (store) {
    case 'agent':
      return tString('activity.store.agent')
    case 'proposals':
      return tString('activity.store.proposals')
    case 'operations':
      return tString('activity.store.operations')
    case 'security':
      return tString('activity.store.security')
  }
}

/** The named-gap notice: which records this page couldn't read, or `null` when it read them all. */
export function gapNotice(unavailable: readonly ActivityStore[]): string | null {
  if (unavailable.length === 0) return null
  return tString('activity.gap', {
    count: unavailable.length,
    stores: formatConjunctionList(unavailable.map(storeName)),
  })
}

export function sourceLabel(source: ActivitySource): string | null {
  switch (source.type) {
    case 'askCmdr':
      return tString('activity.source.askCmdr', { trigger: source.trigger ?? 'other' })
    case 'outsideClient':
      return source.clientName ?? tString('activity.source.outsideClient')
    case 'person':
      return tString('activity.source.person')
    case 'unattributed':
      return null
  }
}

function reachNote(reach: TextReach): string {
  switch (reach) {
    case 'cloudProvider':
      return tString('activity.reach.cloudProvider')
    case 'localModel':
      return tString('activity.reach.localModel')
    case 'outsideClient':
      return tString('activity.reach.outsideClient')
    case 'noText':
      return tString('activity.reach.noText')
  }
}

function proposalTag(status: ProposalStatus): { text: string; tone: ActivityTone } {
  switch (status) {
    case 'pending':
      return { text: tString('activity.proposal.pending'), tone: 'waiting' }
    case 'approved':
      return { text: tString('activity.proposal.approved'), tone: 'neutral' }
    case 'interrupted':
      return { text: tString('activity.proposal.interrupted'), tone: 'stopped' }
    case 'completed':
      return { text: tString('activity.proposal.completed'), tone: 'neutral' }
    case 'rejected':
      return { text: tString('activity.proposal.rejected'), tone: 'neutral' }
    case 'retired':
      return { text: tString('activity.proposal.retired'), tone: 'neutral' }
  }
}

/** A tool's past-tense line from the rail's own table, so a read says here what it said in the chat. */
function toolDoneLabel(tool: string, fallback: MessageKey): string {
  return tString(TOOL_LABEL_KEYS[tool]?.done ?? fallback)
}

function counted(key: MessageKey, count: number, extra: Record<string, string> = {}): string {
  return tString(key, { count, countText: formatInteger(count), ...extra })
}

/** The title and notes of a security log event. */
function securityWords(event: SecurityActivity): { title: string; notes: string[] } {
  switch (event.event) {
    case 'cloudAiConsentGiven':
      return { title: tString('activity.security.consentGiven'), notes: [] }
    case 'cloudAiConsentWithdrawn':
      return { title: tString('activity.security.consentWithdrawn'), notes: [] }
    case 'mcpServerTurnedOn':
    case 'mcpServerTurnedOff': {
      const title = tString(
        event.event === 'mcpServerTurnedOn' ? 'activity.security.mcpOn' : 'activity.security.mcpOff',
      )
      return { title, notes: event.by === 'launch' ? [tString('activity.security.atLaunch')] : [] }
    }
    case 'mcpContentRead':
      return { title: tString('activity.security.contentRead'), notes: [] }
    case 'mcpRejectionsStarted':
      return {
        title: tString('activity.security.rejectionsStarted'),
        notes: [tString('activity.security.rejectionReason', { reason: event.reason })],
      }
    case 'mcpRejectionsEnded':
      return {
        title: counted('activity.security.rejectionsEnded', event.count),
        notes: [tString('activity.security.rejectionReason', { reason: event.reason })],
      }
    case 'contentRefusalsStarted':
      return {
        title: tString('activity.security.refusalsStarted'),
        notes: [tString('activity.security.protected', { reason: event.reason })],
      }
    case 'contentRefusalsEnded':
      return {
        title: counted('activity.security.refusalsEnded', event.count),
        notes: [tString('activity.security.protected', { reason: event.reason })],
      }
  }
}

function pathsOf(paths: readonly string[], total: number): Pick<ActivityRowView, 'paths' | 'pathTotal'> {
  return { paths: [...paths], pathTotal: Math.max(total, paths.length) }
}

type FileChangeDetail = Extract<ActivityDetail, { kind: 'fileChange' }>

/**
 * A file change says what the Operation log dialog says about it ("Moved 1,200 items", "Copied
 * 30 items, then canceled (1,200 planned)"), from the same journal facts, so the two never word
 * one operation two ways. Tags add only what the summary doesn't: still running, and an undo.
 */
function fileChangeWords(detail: FileChangeDetail): Omit<ActivityRowView, 'source'> {
  const tags: ActivityRowView['tags'] = []
  if (detail.executionStatus === 'queued' || detail.executionStatus === 'running') {
    tags.push({ text: executionStatusLabel(detail.executionStatus), tone: 'waiting' })
  }
  if (detail.rollbackState !== 'notRollbackable' && detail.rollbackState !== 'rollbackable') {
    tags.push({ text: rollbackStateLabel(detail), tone: 'neutral' })
  }
  return {
    icon: 'file',
    title: operationSummary({
      kind: detail.opKind,
      archiveSubkind: detail.archiveSubkind,
      itemCount: detail.itemCount,
      itemsDone: detail.itemsDone,
      itemsSkipped: detail.itemsSkipped,
      executionStatus: detail.executionStatus,
    }),
    tags,
    paths: [],
    pathTotal: 0,
    notes: [],
  }
}

function detailWords(detail: ActivityDetail): Omit<ActivityRowView, 'source'> {
  switch (detail.kind) {
    case 'fileRead':
      return {
        icon: 'eye',
        title: toolDoneLabel(detail.tool, 'activity.read.title'),
        tags: [],
        ...pathsOf(detail.paths, detail.pathCount),
        notes: [reachNote(detail.textReach)],
      }
    case 'memoryWrite':
      return {
        icon: 'pencil',
        title: toolDoneLabel(detail.tool, 'activity.memory.title'),
        tags: [],
        ...pathsOf(detail.path === null ? [] : [detail.path], detail.path === null ? 0 : 1),
        notes: [],
      }
    case 'quietWake':
      return {
        icon: 'clock',
        title: tString('activity.quietWake.title'),
        tags: [],
        ...pathsOf(detail.folders, detail.folderCount),
        notes: detail.reason ? [tString('activity.quietWake.reason', { reason: detail.reason })] : [],
      }
    case 'proposal':
      return {
        icon: 'sparkles',
        title: tString('activity.proposal.title', { name: detail.displayName }),
        tags: [proposalTag(detail.status)],
        paths: [],
        pathTotal: 0,
        notes: detail.rationale ? [detail.rationale] : [],
      }
    case 'fileChange':
      return fileChangeWords(detail)
    case 'security': {
      const { title, notes } = securityWords(detail.event)
      return { icon: 'shield-check', title, tags: [], paths: [], pathTotal: 0, notes }
    }
  }
}

/** Everything one row shows. */
export function activityRowView(entry: ActivityEntry): ActivityRowView {
  return { ...detailWords(entry.detail), source: sourceLabel(entry.source) }
}
