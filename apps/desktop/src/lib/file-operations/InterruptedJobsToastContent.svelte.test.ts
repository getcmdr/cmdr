/** What the message after a crash says, what a screen reader hears, and what its buttons do (#2670). */

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import type { InterruptedJob, OperationItems } from '#lib/ipc/bindings.js'
import { toastSpeech } from '#lib/ui/toast/toast-speech.js'

const { dismissToast, openOperationLog } = vi.hoisted(() => ({ dismissToast: vi.fn(), openOperationLog: vi.fn() }))
vi.mock('#lib/ui/toast/index.js', () => ({ dismissToast }))
vi.mock('#lib/operation-log/operation-log-trigger.svelte.js', () => ({ openOperationLog }))

import InterruptedJobsToastContent from './InterruptedJobsToastContent.svelte'

const oneFile: OperationItems = {
  count: 1,
  kinds: { files: 1, folders: 0 },
  names: ['trip.mov'],
  from: '~/Movies',
  to: 'testnas/Movies',
  zipEdit: null,
}
const threeItems: OperationItems = { ...oneFile, count: 3, kinds: null, names: [] }

function job(over: Partial<InterruptedJob> = {}, items: OperationItems | null = oneFile): InterruptedJob {
  return {
    operationType: 'copy',
    started: true,
    reverses: null,
    extracts: false,
    summary: { source: 'trip.mov', destination: 'Movies', items },
    ...over,
  }
}

let mounted: ReturnType<typeof mount> | null = null

async function show(...jobs: InterruptedJob[]): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(InterruptedJobsToastContent, { target, props: { toastId: 'toast-1', jobs } })
  await tick()
  return target
}

function buttons(target: HTMLElement): HTMLButtonElement[] {
  return [...target.querySelectorAll('button')]
}

function press(target: HTMLElement, label: string): void {
  const button = buttons(target).find((b) => b.textContent.trim() === label)
  if (!button) throw new Error(`no button ${label}`)
  button.click()
}

beforeEach(() => {
  vi.clearAllMocks()
})
afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
})

describe('InterruptedJobsToastContent', () => {
  it('says of one file what happened, that the original is safe, and what to do', async () => {
    expect(toastSpeech(await show(job()))).toBe(
      'Copying was cut off Cmdr closed before it finished copying trip.mov to testnas/Movies. ' +
        'Your original is safe. To finish, copy it again.',
    )
  })

  it('says that some files may have arrived only where they land one by one', async () => {
    const folder = { ...oneFile, kinds: { files: 0, folders: 1 } }
    const cases: [string, InterruptedJob, boolean][] = [
      ['one file', job(), false],
      ['three items', job({}, threeItems), true],
      ['a folder', job({}, folder), true],
      ['one item that may be a folder', job({}, { ...oneFile, kinds: null }), true],
      // An archive reads as one file, and its files land one by one.
      ['an extract', job({ extracts: true }), true],
      ['a zip', job({ operationType: 'compress' }), false],
    ]
    for (const [name, one, some] of cases) {
      const said = toastSpeech(await show(one))
      expect(said.includes('some files may have arrived already'), name).toBe(some)
    }
  })

  it('gives every other kind of job its own sentences', async () => {
    const gone = { ...oneFile, to: null }
    const cases: [InterruptedJob, string, string][] = [
      [
        job({ operationType: 'move' }),
        'Moving was cut off Cmdr closed before it finished moving trip.mov to testnas/Movies.',
        'in its old place or already in the new one',
      ],
      [
        job({ operationType: 'move' }, threeItems),
        'finished moving 3 items to testnas/Movies.',
        'in its old place, in the new one, or in both. To finish, move what’s still in the old place. If Cmdr asks about files that are already there, “Skip all” leaves',
      ],
      [job({ extracts: true }), 'Extracting was cut off', 'extract it again'],
      [job({ operationType: 'delete' }, gone), 'finished deleting trip.mov.', 'delete what’s left'],
      [
        job({ operationType: 'trash' }, gone),
        'Moving to trash was cut off Cmdr closed before it finished this: Moving to trash: trip.mov.',
        'still in its old place',
      ],
      [job({ operationType: 'compress' }), 'compressing trip.mov into testnas/Movies.', 'compress again'],
      [
        job({ operationType: 'archive_edit' }, { ...gone, from: '~/big.zip', zipEdit: 'delete' }),
        'Deleting was cut off Cmdr closed before it finished changing the archive ~/big.zip.',
        'changes all at once',
      ],
      [
        job({
          operationType: 'sync',
          summary: { source: '~/Photos', destination: 'Backup/Photos', items: null },
        }),
        'synchronizing ~/Photos with Backup/Photos.',
        'synchronize the same two folders again',
      ],
      [
        job({ operationType: 'move', reverses: 'move' }, gone),
        'Putting files back was cut off Cmdr closed before it finished this: Putting files back: trip.mov.',
        'roll back what’s left',
      ],
      [job({ operationType: 'tag' }, gone), 'this: Changing tags: trip.mov.', 'do again what’s missing'],
    ]
    for (const [one, happened, next] of cases) {
      const said = toastSpeech(await show(one))
      expect(said).toContain(happened)
      expect(said).toContain(next)
    }
  })

  it('counts what it can’t name', async () => {
    const bare = job({
      operationType: 'move',
      summary: { source: null, destination: null, items: { ...threeItems, to: null } },
    })
    expect(toastSpeech(await show(bare))).toContain('finished this: Moving: 3 items.')
  })

  it('names the first three of several, and counts the rest', async () => {
    const said = toastSpeech(await show(...Array.from({ length: 5 }, () => job())))
    expect(said).toContain('5 jobs didn’t finish Cmdr closed before it finished these:')
    expect(said.split('Copying: trip.mov, to testnas/Movies')).toHaveLength(4)
    expect(said).toContain('and 2 more')
    expect(said).toContain('start each one again')
    expect(toastSpeech(await show(job(), job(), job()))).not.toContain('more')
  })

  it('counts the ones that still waited, and says of each that it hadn’t started', async () => {
    const waiting = job({ started: false })
    const said = toastSpeech(await show(job(), waiting))
    expect(said).toContain('2 jobs didn’t finish')
    expect(said).toContain('Copying: trip.mov, to testnas/Movies (hadn’t started yet)')
    expect(said).toContain('What was done stays done')
    const none = await show(waiting, waiting)
    expect(toastSpeech(none)).toContain('None of them had changed anything yet.')
    expect(toastSpeech(none)).not.toContain('operation log')
  })

  it('says of a lone one that never started that nothing changed, with no log to open', async () => {
    const target = await show(job({ started: false }))
    expect(toastSpeech(target)).toBe(
      'Copying didn’t start Cmdr closed before it could start this: Copying: trip.mov, to testnas/Movies. ' +
        'Nothing has changed. If you still need it, start it again.',
    )
    expect(buttons(target).map((button) => button.textContent.trim())).toEqual(['Dismiss'])
  })

  it('makes the log the first choice only where it helps next', async () => {
    const undo = job({ operationType: 'move', reverses: 'move' })
    for (const [jobs, primary] of [
      [[job()], 'Dismiss'],
      [[undo], 'Open operation log'],
      [[job(), job()], 'Open operation log'],
    ] as const) {
      expect(
        buttons(await show(...jobs))
          .at(-1)
          ?.textContent.trim(),
      ).toBe(primary)
    }
  })

  it('opens the operation log and goes, or only goes', async () => {
    const target = await show(job())
    press(target, 'Dismiss')
    expect(openOperationLog).not.toHaveBeenCalled()
    expect(dismissToast).toHaveBeenLastCalledWith('toast-1')
    press(target, 'Open operation log')
    expect(openOperationLog).toHaveBeenCalledOnce()
    expect(dismissToast).toHaveBeenCalledTimes(2)
  })
})
