/**
 * The clash prompt's "Compare contents" line: offered only for two readable files
 * of one size, its run and its verdict read off the operation's session, only ever
 * for the clash on screen, and "Skip all identical" answering with the modifier.
 * Which state shows when is pinned in `conflict-compare-view.test.ts`; the session's
 * own rules in `../operation-session/operation-session-compare.svelte.test.ts`.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import TransferConflictDialog from './TransferConflictDialog.svelte'
import { CONFLICT_KEYS, DECISION_KEYS_ARM_MS } from '../decision-keys'
import type { ConflictCompareStatus, WriteConflictEvent } from '#lib/tauri-commands/index.js'
import type { ConflictResolution } from '#lib/file-explorer/types.js'
import type { ConflictAnswerOptions } from '../operation-session/operation-session-commands.svelte'
import type { CompareRequestOutcome } from '../operation-session/operation-session-compare.svelte'

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: vi.fn((n: number) => `${String(n)} B`),
  getFileSizeFormat: vi.fn(() => 'binary'),
  getFileSizeUnit: vi.fn(() => 'bytes'),
}))

const openCompareWindow = vi.hoisted(() =>
  vi.fn<typeof import('#lib/file-compare/open-compare.js').openCompareWindow>(),
)
vi.mock('#lib/file-compare/open-compare.js', () => ({ openCompareWindow }))

/** The slice of a session the prompt reads, with a reactive comparison a test drives. */
class FakeSession {
  conflictCompare = $state<ConflictCompareStatus | null>(null)
  compareConflict = vi.fn<(conflictId: number) => Promise<CompareRequestOutcome>>(() => Promise.resolve('started'))
  cancelConflictCompare = vi.fn<(conflictId: number) => Promise<boolean>>(() => Promise.resolve(true))
  syncConflictCompare = vi.fn<() => Promise<void>>(() => Promise.resolve())
}

const bound: { session: FakeSession | null } = $state({ session: null })

// Read through a getter at render time, so the mock never touches `bound` while hoisted.
vi.mock('../operation-session/bind-operation-session.svelte', () => ({
  bindOperationSession: () => ({
    get current() {
      return bound.session
    },
  }),
}))

/** Two plain files of one size: the clash a comparison can say something about. */
function clash(over: Partial<WriteConflictEvent> = {}): WriteConflictEvent {
  return {
    operationId: 'op-1',
    conflictId: 2,
    sourcePath: '/Users/test/src/report.pdf',
    destinationPath: '/Users/test/dest/report.pdf',
    sourceSize: { kind: 'exact', bytes: 4096 },
    destinationSize: { kind: 'exact', bytes: 4096 },
    sourceModified: 1_700_000_000,
    destinationModified: 1_699_000_000,
    destinationIsNewer: false,
    sizeDifference: 0,
    sourceIsDirectory: false,
    destinationIsDirectory: false,
    comparable: true,
    sourceVolumeId: 'src-vol',
    destinationVolumeId: 'dest-vol',
    ...over,
  }
}

function running(over: Partial<ConflictCompareStatus> = {}): ConflictCompareStatus {
  return { conflictId: 2, bytesCompared: 1024, totalBytes: 4096, verdict: null, ...over }
}

const onResolve =
  vi.fn<(resolution: ConflictResolution, applyToAll: boolean, options?: ConflictAnswerOptions) => void>()
const props: { conflictEvent: WriteConflictEvent; isResolvingConflict: boolean } = $state({
  conflictEvent: clash(),
  isResolvingConflict: false,
})

let host: HTMLElement | null = null
let mounted: ReturnType<typeof mount> | null = null

function render(): HTMLElement {
  host = document.createElement('div')
  document.body.appendChild(host)
  const instance = mount(TransferConflictDialog, {
    target: host,
    props: {
      get conflictEvent() {
        return props.conflictEvent
      },
      isCopy: true,
      isMove: false,
      rollbackSupport: 'supported',
      isCancelling: false,
      get isResolvingConflict() {
        return props.isResolvingConflict
      },
      onResolve,
      onCancel: () => {},
    },
  })
  mounted = instance
  const body = instance as unknown as { handleKeydown(event: KeyboardEvent): boolean }
  host.addEventListener('keydown', (event) => body.handleKeydown(event))
  flushSync()
  return host
}

function compareLine(target: HTMLElement): HTMLElement | null {
  return target.querySelector<HTMLElement>('.conflict-compare')
}

function buttonNamed(target: HTMLElement, label: string): HTMLButtonElement | null {
  return (
    Array.from(target.querySelectorAll<HTMLButtonElement>('.conflict-compare button')).find((b) =>
      b.textContent.includes(label),
    ) ?? null
  )
}

function pressLetter(key: string): void {
  host
    ?.querySelector('.conflict-section')
    ?.dispatchEvent(new KeyboardEvent('keydown', { key: key.toLowerCase(), code: `Key${key}`, bubbles: true }))
  flushSync()
}

/** Lets pending promises and a live region's next frame land. */
async function settle(): Promise<void> {
  await vi.advanceTimersByTimeAsync(50)
  flushSync()
}

beforeEach(() => {
  vi.useFakeTimers()
  document.body.innerHTML = ''
  onResolve.mockClear()
  openCompareWindow.mockReset()
  openCompareWindow.mockResolvedValue(undefined)
  props.conflictEvent = clash()
  props.isResolvingConflict = false
  bound.session = new FakeSession()
})

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  vi.useRealTimers()
})

describe('when the prompt offers to compare', () => {
  it('offers it for two readable files of one size', () => {
    const target = render()
    expect(compareLine(target)?.dataset.compareState).toBe('idle')
    expect(buttonNamed(target, 'Compare contents')?.getAttribute('aria-keyshortcuts')).toBe(CONFLICT_KEYS.compare)
  })

  it('offers nothing when the engine can’t compare the two', () => {
    props.conflictEvent = clash({ comparable: false })
    expect(compareLine(render())).toBeNull()
  })

  it('offers nothing when the sizes already differ', () => {
    props.conflictEvent = clash({ destinationSize: { kind: 'exact', bytes: 1024 }, sizeDifference: -3072 })
    expect(buttonNamed(render(), 'Compare contents')).toBeNull()
  })

  it('offers nothing in a window with no session to compare through', () => {
    bound.session = null
    expect(buttonNamed(render(), 'Compare contents')).toBeNull()
  })

  it('asks where the clash’s comparison stands on opening, for a run that started before it', () => {
    render()
    expect(bound.session?.syncConflictCompare).toHaveBeenCalledTimes(1)
  })
})

describe('comparing', () => {
  it('starts on a click, for the clash on screen', async () => {
    const target = render()
    buttonNamed(target, 'Compare contents')?.click()
    await settle()
    expect(bound.session?.compareConflict).toHaveBeenCalledExactlyOnceWith(2)
  })

  it('takes the button away when the engine says the two can’t be compared after all', async () => {
    const session = bound.session
    session?.compareConflict.mockResolvedValue('not_comparable')
    const target = render()
    buttonNamed(target, 'Compare contents')?.click()
    await settle()
    expect(compareLine(target)).toBeNull()
  })

  it('shows the run as a labelled progress bar with a way to stop it', async () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running()
    flushSync()

    const bar = target.querySelector('.conflict-compare [role="progressbar"]')
    expect(bar?.getAttribute('aria-label')).toBe('Comparing contents')
    expect(bar?.getAttribute('aria-valuenow')).toBe('25')
    expect(target.querySelector('.compare-progress-text')?.textContent).toContain('Comparing…')

    buttonNamed(target, 'Stop comparing')?.click()
    await settle()
    expect(bound.session?.cancelConflictCompare).toHaveBeenCalledExactlyOnceWith(2)
  })

  it('shows a spinner instead of a bar when the total isn’t known', () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running({ totalBytes: null })
    flushSync()
    expect(target.querySelector('.conflict-compare [role="progressbar"]')).toBeNull()
    expect(target.querySelector('.conflict-compare .compare-progress-text')).not.toBeNull()
  })

  it('keeps every answer live while it runs', () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running()
    flushSync()
    const overwrite = Array.from(target.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
      b.textContent.includes('Overwrite'),
    )
    expect(overwrite?.disabled).toBe(false)
  })
})

describe('the verdict', () => {
  it('says the contents are the same, and offers to skip every identical file from now on', () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running({ verdict: { type: 'same' } })
    flushSync()

    expect(target.querySelector('.compare-verdict')?.textContent.trim()).toBe('Same contents')
    buttonNamed(target, 'Skip all identical')?.click()
    expect(onResolve).toHaveBeenCalledExactlyOnceWith('skip', false, { skipIdenticalFromNow: true })
  })

  it('says the contents differ, with nothing more to offer', () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running({ verdict: { type: 'differs' } })
    flushSync()
    expect(target.querySelector('.compare-verdict')?.textContent.trim()).toBe('Different contents')
    expect(buttonNamed(target, 'Skip all identical')).toBeNull()
  })

  it('names the file it couldn’t read, never reading that as a difference', () => {
    const target = render()
    if (bound.session) {
      bound.session.conflictCompare = running({ verdict: { type: 'unreadable', side: 'destination' } })
    }
    flushSync()
    expect(target.querySelector('.compare-verdict')?.textContent.trim()).toBe('Couldn’t read the existing file')
  })

  it('offers the button again after a stop', () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running({ verdict: { type: 'cancelled' } })
    flushSync()
    expect(compareLine(target)?.dataset.compareState).toBe('idle')
  })

  it('never shows the previous clash’s verdict on the next one', () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running({ conflictId: 1, verdict: { type: 'same' } })
    flushSync()
    expect(compareLine(target)?.dataset.compareState).toBe('idle')
    expect(target.querySelector('.compare-verdict')).toBeNull()
  })

  it('is spoken once for a screen reader', async () => {
    const target = render()
    if (bound.session) bound.session.conflictCompare = running({ verdict: { type: 'differs' } })
    flushSync()
    await settle()
    expect(target.querySelector('[data-live-announcer]')?.textContent).toBe('Different contents')
  })
})

describe('the letters', () => {
  it('C and I are letters no other answer on the prompt uses', () => {
    const letters = Object.values(CONFLICT_KEYS)
    expect(new Set(letters).size).toBe(letters.length)
  })

  it('C compares and I skips every identical file, each only once its button is there', async () => {
    const target = render()
    vi.advanceTimersByTime(DECISION_KEYS_ARM_MS)
    flushSync()

    pressLetter(CONFLICT_KEYS.skipAllIdentical)
    expect(onResolve).not.toHaveBeenCalled()

    pressLetter(CONFLICT_KEYS.compare)
    await settle()
    expect(bound.session?.compareConflict).toHaveBeenCalledExactlyOnceWith(2)

    if (bound.session) bound.session.conflictCompare = running({ verdict: { type: 'same' } })
    flushSync()
    expect(target.querySelector('.compare-verdict')).not.toBeNull()
    pressLetter(CONFLICT_KEYS.skipAllIdentical)
    expect(onResolve).toHaveBeenCalledExactlyOnceWith('skip', false, { skipIdenticalFromNow: true })
  })

  it('C stops a running comparison', async () => {
    render()
    vi.advanceTimersByTime(DECISION_KEYS_ARM_MS)
    if (bound.session) bound.session.conflictCompare = running()
    flushSync()

    pressLetter(CONFLICT_KEYS.compare)
    await settle()
    expect(bound.session?.cancelConflictCompare).toHaveBeenCalledExactlyOnceWith(2)
  })

  it('C does nothing where there is nothing to compare', async () => {
    props.conflictEvent = clash({ comparable: false })
    render()
    vi.advanceTimersByTime(DECISION_KEYS_ARM_MS)
    flushSync()
    pressLetter(CONFLICT_KEYS.compare)
    await settle()
    expect(bound.session?.compareConflict).not.toHaveBeenCalled()
  })
})

describe('"Show differences…"', () => {
  it('sits next to "Compare contents" before any compare, with its letter', () => {
    const button = buttonNamed(render(), 'Show differences')
    expect(button?.getAttribute('aria-keyshortcuts')).toBe(CONFLICT_KEYS.showDifferences)
  })

  it('sits beside the "Different contents" verdict', () => {
    const target = render()
    if (bound.session) {
      bound.session.conflictCompare = running({ verdict: { type: 'differs' } })
    }
    flushSync()
    expect(compareLine(target)?.dataset.compareState).toBe('differs')
    expect(buttonNamed(target, 'Show differences')).not.toBeNull()
  })

  it('stands alone when the sizes already differ', () => {
    props.conflictEvent = clash({ destinationSize: { kind: 'exact', bytes: 1024 }, sizeDifference: -3072 })
    const target = render()
    expect(buttonNamed(target, 'Compare contents')).toBeNull()
    expect(buttonNamed(target, 'Show differences')).not.toBeNull()
  })

  it.each([
    ['not comparable', { comparable: false }],
    ['no source volume', { sourceVolumeId: null }],
    ['no destination volume', { destinationVolumeId: undefined }],
  ])('is not offered with %s', (_name, over) => {
    props.conflictEvent = clash(over)
    expect(buttonNamed(render(), 'Show differences')).toBeNull()
  })

  it('opens the existing file on the left and the new one on the right, and leaves the prompt open', () => {
    const target = render()
    buttonNamed(target, 'Show differences')?.click()
    expect(openCompareWindow).toHaveBeenCalledExactlyOnceWith(
      { path: '/Users/test/dest/report.pdf', volumeId: 'dest-vol' },
      { path: '/Users/test/src/report.pdf', volumeId: 'src-vol' },
    )
    expect(onResolve).not.toHaveBeenCalled()
  })

  it('answers to V', () => {
    render()
    vi.advanceTimersByTime(DECISION_KEYS_ARM_MS)
    flushSync()
    pressLetter('V')
    expect(openCompareWindow).toHaveBeenCalledTimes(1)
    expect(onResolve).not.toHaveBeenCalled()
  })

  it('does nothing on V while an answer is in flight', () => {
    props.isResolvingConflict = true
    render()
    pressLetter('V')
    expect(openCompareWindow).not.toHaveBeenCalled()
  })
})
