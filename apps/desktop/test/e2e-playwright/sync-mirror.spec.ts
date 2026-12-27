/**
 * E2E for a Synchronize folders (⌥⇧F5) Mirror → run, end to end through the real app: the keys open the
 * dialog on the panes' two folders, the review says what Start will do, Enter starts it, and the files on
 * disk end up where the review promised. Then History undoes the run, part by part, and the right folder is
 * back as it was.
 *
 * The plan's rules, the guards, and the engine's part-by-part journal are pinned in Rust
 * (`crates/cmdr-sync`, `crates/cmdr-operations/src/synchronize/`); what only this suite proves is the wiring:
 * the keys, the dialog, the hand-over to the queue, and real files on a real disk. Shared steps:
 * `sync-helpers.ts`.
 *
 * Runs on both lanes (macOS Playwright and the Linux Docker E2E): the folders are local, so deletes go to the
 * OS trash on both.
 */

import { waitBudget } from './wait-budget.js'
import { test, expect } from './fixtures.js'
import { ensureAppReady } from './helpers.js'
import {
  backToSyncList,
  cleanUpSyncSpec,
  deleteAnywaySwitch,
  goToSyncReview,
  journaledIds,
  makeSyncFixture,
  openSyncDialog,
  PAIR_LEFT as LEFT,
  PAIR_QUIET,
  PAIR_RIGHT as RIGHT,
  PAIR_ROWS as ROWS,
  partsByKind,
  pickSyncMode,
  pressDeleteAnyway,
  readFlatTree,
  resetSyncMemory,
  rollBackInHistory,
  runParts,
  removeSyncFixture,
  startSyncRun,
  syncReviewGroups,
  syncRowActions,
  syncStartEnabled,
  type SyncFixture,
} from './sync-helpers.js'

let fixture: SyncFixture | null = null
/** The run's `trash` parts the test didn't undo itself; the cleanup undoes them, emptying the Trash of them. */
let trashParts: string[] = []

test.describe('Synchronize folders: Mirror →', () => {
  test.describe.configure({ timeout: waitBudget(60000) })

  test.beforeEach(async ({ tauriPage }) => {
    await ensureAppReady(tauriPage)
    await resetSyncMemory(tauriPage)
    fixture = makeSyncFixture('mirror', LEFT, RIGHT)
    trashParts = []
  })

  test.afterEach(async ({ tauriPage }) => {
    await cleanUpSyncSpec(tauriPage, fixture, trashParts)
  })

  /**
   * Opens the dialog, picks Mirror →, checks the plan and the review, starts the run, and returns its
   * journaled parts.
   */
  async function runMirror(page: Parameters<typeof openSyncDialog>[0], sides: SyncFixture) {
    const before = await journaledIds(page)
    await openSyncDialog(page, sides, ROWS)
    await pickSyncMode(page, 'Mirror →')

    // The plan, row by row: copy what only the left has, delete what only the right has, leave the rest.
    await expect
      .poll(() => syncRowActions(page, ROWS), { timeout: waitBudget(5000) })
      .toEqual({
        ...PAIR_QUIET,
        'bravo.txt': 'toRight',
        'foxtrot.txt': 'toRight',
        'delta.txt': 'delete:right',
        'echo.txt': 'delete:right',
      })

    await goToSyncReview(page)
    // A local folder has a Trash, so the deletes go there; nothing here is deleted for good.
    expect(await syncReviewGroups(page)).toEqual([
      { title: 'Copy to the right', note: '', counts: expect.stringContaining('2 files') as unknown as string },
      {
        title: 'Move to the Trash on the right',
        note: '',
        counts: expect.stringContaining('2 files') as unknown as string,
      },
    ])

    await startSyncRun(page)

    // A run journals each kind of work as its own operation (here a copy and a trash), and History lists
    // those, newest first.
    const parts = await runParts(page, before, 2)
    trashParts = parts.filter((p) => p.kind === 'trash').map((p) => p.opId)
    return parts
  }

  test('⌥⇧F5, Mirror →, review, and Enter make the right folder a copy of the left, deletes to the Trash', async ({
    tauriPage,
  }) => {
    const sides = fixture as SyncFixture
    const parts = await runMirror(tauriPage, sides)

    // The copies landed, the extras left, and nothing else changed: not the left, not the shared files.
    expect(readFlatTree(sides.right)).toEqual(LEFT)
    expect(readFlatTree(sides.left)).toEqual(LEFT)
    // The two extras went to the Trash as one undoable part, not deleted for good.
    expect(partsByKind(parts)).toEqual(['copy:2', 'trash:2'])
  })

  test('A run past the deletion limit starts only once its switch is on, and a trip to the list turns it off', async ({
    tauriPage,
  }) => {
    // Two shared files and 12 extras: past a small folder's ten items, and most of them would go.
    const shared = { 'alpha.txt': 'test content alpha\n', 'kilo.txt': 'test content kilo\n' }
    const extras = Object.fromEntries(
      Array.from({ length: 12 }, (_, n) => [`extra_${String(n).padStart(2, '0')}.txt`, 'test content extra\n']),
    )
    removeSyncFixture(fixture)
    const sides = makeSyncFixture('mirror', shared, { ...shared, ...extras })
    fixture = sides
    const before = await journaledIds(tauriPage)
    // The first rows are enough: a short window draws only so many.
    await openSyncDialog(tauriPage, sides, ['alpha.txt', 'extra_00.txt'])
    await pickSyncMode(tauriPage, 'Mirror →')
    await goToSyncReview(tauriPage)

    const off = { label: 'Delete 12 items anyway', on: false }
    await expect.poll(() => deleteAnywaySwitch(tauriPage), { timeout: waitBudget(5000) }).toEqual(off)
    expect(await syncStartEnabled(tauriPage)).toBe(false)
    await pressDeleteAnyway(tauriPage)
    await expect.poll(() => syncStartEnabled(tauriPage), { timeout: waitBudget(5000) }).toBe(true)

    // Back to the list and to the review again: a new review, a new question.
    await backToSyncList(tauriPage)
    await goToSyncReview(tauriPage)
    await expect.poll(() => deleteAnywaySwitch(tauriPage), { timeout: waitBudget(5000) }).toEqual(off)
    expect(readFlatTree(sides.right)).toEqual({ ...shared, ...extras })

    await pressDeleteAnyway(tauriPage)
    await expect.poll(() => syncStartEnabled(tauriPage), { timeout: waitBudget(5000) }).toBe(true)
    await startSyncRun(tauriPage)
    const parts = await runParts(tauriPage, before, 1)
    trashParts = parts.map((p) => p.opId)
    expect(partsByKind(parts)).toEqual(['trash:12'])
    expect(readFlatTree(sides.right)).toEqual(shared)
  })

  test('History undoes the run: the copies go and the trashed files come back', async ({ tauriPage }) => {
    const sides = fixture as SyncFixture
    const parts = await runMirror(tauriPage, sides)
    expect(readFlatTree(sides.right)).toEqual(LEFT)

    // Part by part, newest first, as `undo_operations` reverses them.
    for (const part of parts) await rollBackInHistory(tauriPage, part.opId)
    trashParts = []

    expect(readFlatTree(sides.right)).toEqual(RIGHT)
    expect(readFlatTree(sides.left)).toEqual(LEFT)
  })
})
