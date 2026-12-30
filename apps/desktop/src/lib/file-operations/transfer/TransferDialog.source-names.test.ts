/** A move nobody picked in a pane just now (a clipboard entry an earlier run wrote): what its dialog says and when it takes keys. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { tick } from 'svelte'
import { ARM_QUIET_MS } from '#lib/ui/started-elsewhere-guard.js'
import type { MoveDoubt } from '#lib/tauri-commands/index.js'
import { flushMicrotasks, mountDialog, scanState, type ConfirmFn } from './test-transfer-dialog-harness'

const SERVER = 'sftp-testnas-local-22-0123456789abcdef'
const FOLDER = 'sftp://test_user_1@testnas.local:22/clip'

function mountMove(sourcePaths: string[], doubt?: MoveDoubt, onConfirm?: ConfirmFn): HTMLElement {
  return mountDialog({
    operationType: 'move',
    sourcePaths,
    sourceFolderPath: FOLDER,
    doubt,
    // As `clipboard-operations.ts` opens it: nobody asked the server which are folders.
    ...(doubt ? { fileCount: 0, folderCount: 0 } : {}),
    onConfirm,
  })
}

async function namesOf(sourcePaths: string[], doubt?: MoveDoubt): Promise<(string | null)[]> {
  const target = mountMove(sourcePaths, doubt)
  await flushMicrotasks()
  return [...target.querySelectorAll('.source-names li')].map((item) => item.textContent)
}

describe('the names in the transfer dialog', () => {
  it('says each item, and where a deeper one is', async () => {
    expect(await namesOf([`${FOLDER}/a.jpg`, `${FOLDER}/old/b.jpg`], 'earlierRun')).toEqual(['a.jpg', 'old/b.jpg'])
  })

  it('says how many more there are past the first five', async () => {
    const paths = Array.from({ length: 8 }, (_, i) => `${FOLDER}/${String(i)}.jpg`)
    expect(await namesOf(paths, 'earlierRun')).toEqual(['0.jpg', '1.jpg', '2.jpg', '3.jpg', '4.jpg', 'and 3 more'])
  })

  it('stays out of a transfer picked in a pane', async () => {
    expect(await namesOf([`${FOLDER}/a.jpg`])).toEqual([])
  })
})

describe('the line that says why it asks', () => {
  it.each<{ doubt: MoveDoubt; says: string }>([
    {
      doubt: 'earlierRun',
      says: 'Cmdr restarted after these went on the clipboard, so other files may have these names now. Check them first.',
    },
    {
      doubt: 'notLatest',
      says: 'Another app may have changed the clipboard since, so these may not be the files you cut or copied last. Check them first.',
    },
    {
      doubt: 'alreadyMoved',
      says: 'The files you cut are already gone from here, so other files may have these names now. Check them first.',
    },
    {
      doubt: 'lastMoveUnclear',
      says: 'The last move may have taken some of these, so other files may have these names now. Check them first.',
    },
  ])('$doubt', async ({ doubt, says }) => {
    const target = mountMove([`${FOLDER}/a.jpg`], doubt)
    await flushMicrotasks()

    const line = target.querySelector('#transfer-doubt')
    expect(line?.textContent.trim()).toBe(says)
    // A screen reader hears it as the dialog opens.
    expect(target.querySelector('[role="dialog"]')?.getAttribute('aria-describedby')).toBe('transfer-doubt')
  })

  it('stays out of a transfer picked in a pane', async () => {
    const target = mountMove([`${FOLDER}/a.jpg`])
    await flushMicrotasks()
    expect(target.querySelector('#transfer-doubt')).toBeNull()
    expect(target.querySelector('[role="dialog"]')?.hasAttribute('aria-describedby')).toBe(false)
  })
})

it('counts no items it knows nothing about where a move on one volume counts nothing either', async () => {
  const target = mountDialog({
    operationType: 'move',
    sourcePaths: [`${FOLDER}/a`, `${FOLDER}/b`],
    sourceFolderPath: FOLDER,
    sourceVolumeId: SERVER,
    currentVolumeId: SERVER,
    destinationPath: 'sftp://test_user_1@testnas.local:22/other',
    doubt: 'earlierRun',
    fileCount: 0,
    folderCount: 0,
  })
  await flushMicrotasks()

  expect(target.querySelector('#dialog-title')?.textContent).toBe('Move')
  expect(target.querySelector('.source-names')).not.toBeNull()
  expect(scanState(target), 'no "0 files, 0 folders" over the names').toBeNull()
})

describe('an Enter pressed as the dialog comes up', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] })
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  /** `flushMicrotasks` on the stopped clock, so a slow machine can't arm the dialog by itself. */
  async function settle(): Promise<void> {
    for (let i = 0; i < 8; i++) {
      await vi.advanceTimersByTimeAsync(0)
      await tick()
    }
  }

  function pressEnter(target: HTMLElement): void {
    const overlay = target.querySelector('.modal-overlay')
    if (!overlay) throw new Error('no dialog')
    for (const type of ['keydown', 'keyup']) {
      overlay.dispatchEvent(new KeyboardEvent(type, { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }))
    }
  }

  it('moves nothing until the person had time to read what goes', async () => {
    const onConfirm = vi.fn<ConfirmFn>()
    const target = mountMove([`${FOLDER}/a.jpg`], 'earlierRun', onConfirm)
    await settle()

    pressEnter(target)
    await settle()
    expect(onConfirm).not.toHaveBeenCalled()

    vi.advanceTimersByTime(ARM_QUIET_MS)
    pressEnter(target)
    await settle()
    expect(onConfirm).toHaveBeenCalledOnce()
  })
})
