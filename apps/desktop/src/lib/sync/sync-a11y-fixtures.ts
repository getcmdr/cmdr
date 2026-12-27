/**
 * Shared fixtures for the Synchronize folders a11y tests (`SyncGrid`, `SyncReview`, and the
 * presets in `presets-host.a11y.test.ts` each mount their component over a real `createSyncState`
 * whose IPC is mocked): rows of every shape the grid words, a review with a guard refusal and a permanent
 * delete, and the mock priming that opens a session on them.
 */
import type { SyncReview, SyncRow } from '#lib/tauri-commands/sync.js'
import type { SyncDialogRequest } from './sync-trigger.svelte'

const file = (name: string, size: number, mtime: number) => ({
  name,
  size,
  mtime,
  kind: 'file' as const,
  holdsUnlisted: false,
})
const dir = (name: string, holdsUnlisted = false) => ({
  name,
  size: null,
  mtime: null,
  kind: 'dir' as const,
  holdsUnlisted,
})

function row(itemId: number, patch: Partial<SyncRow>): SyncRow {
  return {
    itemId,
    depth: 0,
    isFolder: false,
    expanded: false,
    hasChildren: false,
    name: 'x',
    left: null,
    right: null,
    verdict: 'equal',
    action: 'nothing',
    defaultAction: 'nothing',
    userChanged: false,
    isUndecided: false,
    choices: [patch.action ?? 'nothing'],
    undecidedReason: null,
    ...patch,
  }
}

/** A folder holding unlisted items, a copy, a delete, a type conflict, and an undecided row. */
export const ROWS: SyncRow[] = [
  row(0, {
    isFolder: true,
    expanded: true,
    hasChildren: true,
    name: 'docs',
    left: dir('docs'),
    right: dir('docs', true),
  }),
  row(1, {
    depth: 1,
    name: 'report.pdf',
    left: file('report.pdf', 120_000, 1_765_000_000),
    right: file('report.pdf', 90_000, 1_760_000_000),
    verdict: 'leftNewer',
    action: 'copyToRight',
    defaultAction: 'copyToRight',
    choices: ['copyToRight', 'skip'],
  }),
  row(2, {
    depth: 1,
    name: 'old.txt',
    right: file('old.txt', 10, 1_700_000_000),
    verdict: 'rightOnly',
    action: 'deleteRight',
    defaultAction: 'deleteRight',
    choices: ['deleteRight', 'skip'],
  }),
  row(3, {
    name: 'archive',
    left: file('archive', 5, 1_765_000_000),
    right: dir('archive'),
    verdict: 'typeConflict',
    action: 'undecided',
    defaultAction: 'undecided',
    isUndecided: true,
    choices: ['undecided', 'copyToRight', 'skip'],
    undecidedReason: 'kindsDiffer',
  }),
  row(4, {
    name: 'photo.jpg',
    left: file('photo.jpg', 4_000_000, 1_765_000_000),
    verdict: 'leftOnly',
    action: 'skip',
    defaultAction: 'copyToRight',
    userChanged: true,
    choices: ['skip', 'copyToRight'],
  }),
]

const group = (files: number, bytes = 0) => ({ files, folders: 0, bytes })

/** A review with an older-overwrites-newer group, a permanent delete, a refusal, and a caution. */
export const REVIEW: SyncReview = {
  summary: {
    olderOverwritesNewer: group(1, 2000),
    overwrites: group(0),
    copiesToRight: group(3, 4_000_000),
    copiesToLeft: group(0),
    trashLeft: group(0),
    trashRight: group(0),
    permanentLeft: group(0),
    permanentRight: group(2, 20),
    undecided: 1,
  },
  guards: {
    refusals: [{ type: 'tooManyRemovals', side: 'right', removing: 2, total: 3, limitPercent: 50 }],
    warnings: [{ type: 'unreadableFolders', count: 1 }],
  },
  deletes: { left: 'trash', right: 'permanent' },
  planRevision: 1,
}

const COUNTS = { leftToRight: 2, equal: 0, differs: 0, rightToLeft: 1, duplicates: 3, singles: 2, contentPending: 0 }

export const REQUEST: SyncDialogRequest = {
  left: { volumeId: 'root', path: '/tmp/test_left' },
  right: { volumeId: 'root', path: '/tmp/test_right' },
  mode: 'mirrorRight',
  proposal: null,
  initiator: 'user',
  guard: false,
}

type MockFn = { mockResolvedValue: (value: unknown) => unknown }

/** Primes the hoisted IPC mocks to open a session on `ROWS` and `REVIEW`. */
export function primeIpc(ipc: Record<string, MockFn>): void {
  ipc.onSyncWalkProgress.mockResolvedValue(() => {})
  ipc.onSyncContentProgress.mockResolvedValue(() => {})
  ipc.syncOpen.mockResolvedValue({ ok: true, value: { sessionId: 'S' } })
  ipc.syncWaitReady.mockResolvedValue({
    ok: true,
    value: { generation: 1, totalRows: ROWS.length, counts: COUNTS, review: REVIEW },
  })
  ipc.syncGetRows.mockResolvedValue({ ok: true, value: { generation: 1, totalRows: ROWS.length, rows: ROWS } })
  ipc.syncSummary.mockResolvedValue({ ok: true, value: REVIEW })
  ipc.syncCancel.mockResolvedValue({ ok: true, value: false })
  ipc.syncClose.mockResolvedValue(true)
  ipc.getSyncLastSettings.mockResolvedValue(null)
  ipc.saveSyncLastSettings.mockResolvedValue(undefined)
  ipc.getSyncPresets.mockResolvedValue([
    { id: 'p1', name: 'Documents to NAS', mode: 'mirrorRight' },
    { id: 'p2', name: 'Photos', mode: 'bothWays' },
  ])
}
