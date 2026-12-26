/**
 * Activity entries for tests: one of each kind, with obviously fake paths. `entry(n, detail)`
 * stamps a key, so lists of them page and key like real ones.
 */

import type { ActivityDetail, ActivityEntry, ActivitySource, ActivityStore } from '#lib/ipc/bindings.js'

const BASE_MS = 1_766_000_000_000

const STORE_OF: Record<ActivityDetail['kind'], ActivityStore> = {
  fileRead: 'agent',
  memoryWrite: 'agent',
  quietWake: 'agent',
  proposal: 'proposals',
  fileChange: 'operations',
  security: 'security',
}

export function entry(
  n: number,
  detail: ActivityDetail,
  source: ActivitySource = { type: 'askCmdr', trigger: 'chat' },
): ActivityEntry {
  const atMs = BASE_MS - n * 60_000
  return {
    key: { atMs, store: STORE_OF[detail.kind], id: String(n).padStart(20, '0') },
    atMs,
    source,
    detail,
  }
}

export const READ: ActivityDetail = {
  kind: 'fileRead',
  tool: 'inspect_file',
  paths: ['/Users/test_user_1/Documents/notes-1.txt', '/Users/test_user_1/Documents/notes-2.txt'],
  pathCount: 2,
  textReach: 'cloudProvider',
}

export const MANY_READS: ActivityDetail = {
  kind: 'fileRead',
  tool: 'image_facts',
  paths: Array.from({ length: 50 }, (_, i) => `/Users/test_user_1/Pictures/photo-${String(i + 1)}.jpg`),
  pathCount: 120,
  textReach: 'localModel',
}

export const MEMORY: ActivityDetail = { kind: 'memoryWrite', tool: 'memory_write', path: 'preferences.md' }

export const QUIET: ActivityDetail = {
  kind: 'quietWake',
  reason: 'Only a few new downloads, nothing worth tidying yet.',
  folders: ['/Users/test_user_1/Downloads'],
  folderCount: 1,
}

export const PROPOSAL: ActivityDetail = {
  kind: 'proposal',
  groupId: 7,
  verb: 'move',
  status: 'pending',
  displayName: 'Move 12 screenshots to Pictures',
  rationale: 'They’ve piled up on the desktop over the last week.',
  decidedAtMs: null,
}

export const FILE_CHANGE: ActivityDetail = {
  kind: 'fileChange',
  opId: 'op-1',
  opKind: 'move',
  archiveSubkind: null,
  executionStatus: 'done',
  rollbackState: 'rollbackable',
  nothingRolledBack: false,
  itemCount: 1200,
  itemsDone: 1200,
  itemsSkipped: 0,
}

export const CONSENT: ActivityDetail = { kind: 'security', event: { event: 'cloudAiConsentGiven' } }

/** One of each kind, newest first, the way a first page arrives. */
export function oneOfEach(): ActivityEntry[] {
  return [
    entry(1, PROPOSAL, { type: 'askCmdr', trigger: 'wake' }),
    entry(2, READ, { type: 'askCmdr', trigger: 'wake' }),
    entry(3, QUIET, { type: 'askCmdr', trigger: 'wake' }),
    entry(4, FILE_CHANGE, { type: 'outsideClient', clientName: null }),
    entry(5, MEMORY),
    entry(6, MANY_READS),
    entry(7, CONSENT, { type: 'person' }),
  ]
}
