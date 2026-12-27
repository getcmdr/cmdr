/**
 * Tier 3 a11y tests for `SyncDialog.svelte`: the list step (a treegrid with a folder bar,
 * copies, a delete, an undecided row, and an equal one) and the review step (groups, a guard
 * refusal, and a caution), plus the keys that reach the backend from the list and the review.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import type { SyncReview, SyncRow } from '#lib/tauri-commands/sync.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import SyncDialog from './SyncDialog.svelte'
import { openSyncDialog, closeSyncDialog, syncDialogState, type SyncDialogRequest } from './sync-trigger.svelte'

const { ipc } = vi.hoisted(() => ({
  ipc: {
    syncOpen: vi.fn(),
    syncWaitReady: vi.fn(),
    syncCancel: vi.fn(),
    syncClose: vi.fn(),
    syncGetRows: vi.fn(),
    syncSetExpanded: vi.fn(),
    syncSetFilters: vi.fn(),
    syncSetAction: vi.fn(),
    syncResetAction: vi.fn(),
    syncSetOptions: vi.fn(),
    syncCompareContents: vi.fn(),
    syncSummary: vi.fn(),
    syncStart: vi.fn(),
    onSyncWalkProgress: vi.fn(),
    onSyncContentProgress: vi.fn(),
    getSyncPresets: vi.fn(),
    saveSyncPreset: vi.fn(),
    deleteSyncPreset: vi.fn(),
    renameSyncPreset: vi.fn(),
    moveSyncPreset: vi.fn(),
    getSyncLastSettings: vi.fn(),
    saveSyncLastSettings: vi.fn(),
  },
}))
vi.mock('#lib/tauri-commands/sync.js', () => ipc)
const { openCompareWindow } = vi.hoisted(() => ({ openCompareWindow: vi.fn(() => Promise.resolve()) }))
vi.mock('#lib/file-compare/open-compare.js', () => ({ openCompareWindow }))
vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  getHomeFolder: vi.fn(() => Promise.resolve('/Users/test_user_1')),
}))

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

const ROWS: SyncRow[] = [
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
  }),
  row(2, {
    depth: 1,
    name: 'old.txt',
    right: file('old.txt', 10, 1_700_000_000),
    verdict: 'rightOnly',
    action: 'deleteRight',
    defaultAction: 'deleteRight',
  }),
  row(3, {
    name: 'notes.md',
    left: file('notes.md', 5, 1_765_000_000),
    right: file('notes.md', 6, 1_765_000_000),
    verdict: 'differs',
    action: 'undecided',
    defaultAction: 'undecided',
    isUndecided: true,
  }),
  row(4, { name: 'same.txt', left: file('same.txt', 4, 1_765_000_000), right: file('same.txt', 4, 1_765_000_000) }),
  row(5, {
    name: 'photo.jpg',
    left: file('photo.jpg', 4_000_000, 1_765_000_000),
    verdict: 'leftOnly',
    action: 'skip',
    defaultAction: 'copyToRight',
    userChanged: true,
  }),
]

const g = (files: number, bytes = 0) => ({ files, folders: 0, bytes })
const REVIEW: SyncReview = {
  summary: {
    olderOverwritesNewer: g(1, 2000),
    overwrites: g(0),
    copiesToRight: g(3, 4_000_000),
    copiesToLeft: g(0),
    trashLeft: g(0),
    trashRight: g(0),
    permanentLeft: g(0),
    permanentRight: g(2, 20),
    undecided: 1,
  },
  guards: {
    refusals: [{ type: 'tooManyRemovals', side: 'right', removing: 2, total: 3, limitPercent: 50 }],
    warnings: [{ type: 'unreadableFolders', count: 1 }],
  },
  deletes: { left: 'trash', right: 'permanent' },
  planRevision: 1,
}

const COUNTS = { leftToRight: 2, equal: 1, differs: 1, rightToLeft: 1, duplicates: 3, singles: 2, contentPending: 0 }

async function settle(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await tick()
    await new Promise((resolve) => setTimeout(resolve, 0))
  }
}

async function mountDialog(
  startedBy: Pick<SyncDialogRequest, 'initiator' | 'guard'> = { initiator: 'user', guard: false },
): Promise<{ target: HTMLElement; close: () => void }> {
  closeSyncDialog()
  openSyncDialog({
    left: { volumeId: 'root', path: '/Users/test_user_1/Documents' },
    right: { volumeId: 'smb-testnas.local', path: '/backup/Documents' },
    mode: 'mirrorRight',
    proposal: null,
    ...startedBy,
  })
  const request = syncDialogState.request
  if (request === null) throw new Error('no request')
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(SyncDialog, { target, props: { request, host: undefined } })
  await settle()
  return {
    target,
    close: () => {
      void unmount(component)
      target.remove()
    },
  }
}

function press(target: Element, init: KeyboardEventInit): void {
  target.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init }))
}

describe('SyncDialog', () => {
  beforeEach(() => {
    vi.clearAllMocks()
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
    ipc.getSyncPresets.mockResolvedValue([{ id: 'p1', name: 'Documents to NAS', mode: 'mirrorRight' }])
    ipc.syncSetAction.mockResolvedValue({ ok: true, value: { changed: { from: 0, to: 1 }, totalRows: ROWS.length } })
  })

  it('the list step, a treegrid of every kind of row, has no violations', async () => {
    const { target, close } = await mountDialog()
    const grid = document.querySelector('[role="treegrid"]')
    expect(grid).not.toBeNull()
    expect(document.querySelectorAll('[role="treegrid"] [role="row"][aria-level]').length).toBe(ROWS.length)
    // Each row says its verdict and action in words, never by color alone.
    expect(grid?.textContent).toContain('Newer on the left')
    expect(grid?.textContent).toContain('Delete on the right')
    expect(grid?.textContent).toContain('You changed this')
    // A folder holding what the list doesn't show says why a sync keeps it.
    expect(grid?.textContent).toContain('holds items the list doesn’t show')
    await expectNoA11yViolations(target)
    close()
  })

  it('a row key from the list sends that row’s action', async () => {
    const { close } = await mountDialog()
    const grid = document.querySelector<HTMLElement>('[role="treegrid"]')
    grid?.focus()
    press(grid as HTMLElement, { key: ' ', code: 'Space' })
    await settle()
    expect(ipc.syncSetAction).toHaveBeenCalledWith('S', 1, 0, 'skip')
    close()
  })

  it('a refused row key shows as a warning tooltip on the cursor row, said aloud, and leaves the status slot alone', async () => {
    ipc.syncSetAction.mockResolvedValue({
      ok: false,
      error: { type: 'actionRefused', refusal: { type: 'compareOnly' } },
    })
    const { target, close } = await mountDialog()
    const status = document.querySelector('.show-row [role="status"]')
    const statusBefore = status?.textContent
    const grid = document.querySelector<HTMLElement>('[role="treegrid"]')
    grid?.focus()
    press(grid as HTMLElement, { key: ' ', code: 'Space' })
    await settle()

    const words = '“Compare only” changes nothing. Pick another mode to copy or delete.'
    const tip = document.querySelector<HTMLElement>('.cmdr-tooltip.visible')
    expect(tip?.textContent).toBe(words)
    expect(tip?.classList.contains('cmdr-tooltip-warning')).toBe(true)
    const cursorRow = document.querySelector('[role="treegrid"] .column-list-row[data-index="0"]')
    expect(cursorRow?.getAttribute('aria-describedby')).toContain(tip?.id)
    expect(document.querySelector('[aria-live]')?.textContent).toContain(words)
    expect(status?.textContent).toBe(statusBefore)
    await expectNoA11yViolations(target)

    // The next key takes it down.
    press(grid as HTMLElement, { key: 'ArrowDown', code: 'ArrowDown' })
    expect(document.querySelector('.cmdr-tooltip.visible')).toBeNull()
    close()
  })

  it('= opens the compare window on the cursor row’s two files, and only on a file pair', async () => {
    const { close } = await mountDialog()
    const grid = document.querySelector<HTMLElement>('[role="treegrid"]')
    grid?.focus()
    // The cursor starts on the `docs` folder pair: nothing to compare.
    press(grid as HTMLElement, { key: '=', code: 'Equal' })
    await settle()
    expect(openCompareWindow).not.toHaveBeenCalled()
    expect(document.body.textContent).toContain('Compare by content needs a file on both sides of the row.')
    press(grid as HTMLElement, { key: 'ArrowDown', code: 'ArrowDown' })
    await settle()
    press(grid as HTMLElement, { key: '=', code: 'Equal' })
    await settle()
    expect(openCompareWindow).toHaveBeenCalledWith(
      { path: '/Users/test_user_1/Documents/docs/report.pdf', volumeId: 'root' },
      { path: '/backup/Documents/docs/report.pdf', volumeId: 'smb-testnas.local' },
    )
    close()
  })

  it('the review step, with a guard refusal, has no violations and keeps Start disabled', async () => {
    const { target, close } = await mountDialog()
    const review = [...document.querySelectorAll('button')].find((b) => b.textContent.includes('Synchronize…'))
    review?.click()
    await settle()
    expect(document.querySelector('.refusals')?.textContent).toContain('more than the 50% limit')
    expect(document.body.textContent).toContain('Older files replace newer ones')
    expect(document.body.textContent).toContain('That folder has no Trash')
    const start = [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Start')
    expect(start?.disabled).toBe(true)
    await expectNoA11yViolations(target)
    close()
  })

  it('the review of an agent’s plan says who started it beside what it deletes, with the switch off', async () => {
    const { target, close } = await mountDialog({ initiator: 'agent', guard: true })
    const button = (words: string) =>
      [...document.querySelectorAll('button')].find((b) => b.textContent.trim().includes(words))
    button('Synchronize…')?.click()
    await settle()
    expect(target.textContent).toContain('An agent started this.')
    expect(target.textContent).toContain('That folder has no Trash')
    expect(document.querySelector<HTMLInputElement>('.refused [role="switch"]')?.checked).toBe(false)
    expect(button('Start')?.disabled).toBe(true)
    await expectNoA11yViolations(target)
    close()
  })

  it('Start works while “Delete 2 items anyway” is on, for the plan shown, and a new review turns it off', async () => {
    const { target, close } = await mountDialog()
    const button = (words: string) =>
      [...document.querySelectorAll('button')].find((b) => b.textContent.trim().includes(words))
    button('Synchronize…')?.click()
    await settle()
    const accept = () => document.querySelector<HTMLInputElement>('.refused [role="switch"]')
    expect(accept()?.checked).toBe(false)

    accept()?.click()
    await settle()
    expect(accept()?.checked).toBe(true)
    expect(button('Start')?.disabled).toBe(false)
    await expectNoA11yViolations(target)

    ipc.syncStart.mockResolvedValue({
      ok: false,
      error: { type: 'reviewChanged', review: { ...REVIEW, planRevision: 2 } },
    })
    button('Start')?.click()
    await settle()
    expect(ipc.syncStart).toHaveBeenCalledWith('S', expect.any(Number), false, 1)
    expect(accept()?.checked).toBe(false)
    expect(button('Start')?.disabled).toBe(true)

    // Off again after a change made from the review step: the show filters' keys work there too.
    accept()?.click()
    await settle()
    expect(accept()?.checked).toBe(true)
    ipc.syncSetFilters.mockResolvedValue({ ok: true, value: { totalRows: 6, counts: COUNTS } })
    ipc.syncSummary.mockResolvedValue({ ok: true, value: { ...REVIEW, planRevision: 3 } })
    press(document.querySelector('.modal-overlay') as HTMLElement, { key: '2', code: 'Digit2', ctrlKey: true })
    await settle()
    expect(ipc.syncSetFilters).toHaveBeenCalled()
    expect(accept()?.checked).toBe(false)
    close()
  })
})
