/**
 * Tests for `createViewerStepping`: N / P in the viewer. The backend's answers and the toast
 * store are mocked; the page's open and show are spies.
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'

import { createViewerStepping, stepForKey } from './viewer-stepping.svelte'
import type { ViewerStep, ViewerStepError } from '#lib/ipc/bindings.js'

type StepAnswer = { status: 'ok'; data: ViewerStep } | { status: 'error'; error: ViewerStepError }

const { stepMock, canStepMock, setStepStateMock, addToast, dismissToast } = vi.hoisted(() => ({
  stepMock: vi.fn<() => Promise<unknown>>(),
  canStepMock: vi.fn(() => Promise.resolve({ previous: false, next: true })),
  setStepStateMock: vi.fn(() => Promise.resolve()),
  addToast: vi.fn(),
  dismissToast: vi.fn(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  viewerStep: stepMock,
  viewerCanStep: canStepMock,
  viewerSetStepState: setStepStateMock,
  asViewerError: (e: unknown) => (e as { viewerError?: { kind: string } }).viewerError ?? null,
}))
vi.mock('#lib/ui/toast/toast-store.svelte.js', () => ({ addToast, dismissToast }))
vi.mock('#lib/intl/messages.svelte.js', () => ({ tString: (key: string) => key }))

const log = { warn: vi.fn(), debug: vi.fn(), info: vi.fn(), error: vi.fn() }
const BOTH = { previous: true, next: true }

function answer(path: string, canStep = BOTH): void {
  const step: StepAnswer = { status: 'ok', data: { path, canStep } }
  stepMock.mockResolvedValueOnce(step)
}

function refuse(error: ViewerStepError): void {
  const refusal: StepAnswer = { status: 'error', error }
  stepMock.mockResolvedValueOnce(refusal)
}

function setup({ isBusy = () => false }: { isBusy?: () => boolean } = {}) {
  const open = vi.fn((path: string) => Promise.resolve(`session of ${path}`))
  const show = vi.fn(() => Promise.resolve())
  const discard = vi.fn()
  const stepping = createViewerStepping<string>({
    windowLabel: () => 'viewer-1',
    isBusy,
    open,
    show,
    discard,
    log: log as never,
  })
  return { stepping, open, show, discard }
}

beforeEach(() => {
  vi.clearAllMocks()
  stepMock.mockReset()
  vi.spyOn(document, 'hasFocus').mockReturnValue(true)
})

describe('createViewerStepping', () => {
  it('opens the file the backend answers, shows it, and pushes which ways are left', async () => {
    const { stepping, open, show } = setup()
    answer('/photos/b.jpg', { previous: true, next: false })

    await stepping.step('next')

    expect(stepMock).toHaveBeenCalledWith('viewer-1', 'next')
    expect(open).toHaveBeenCalledWith('/photos/b.jpg')
    expect(show).toHaveBeenCalledExactlyOnceWith({
      path: '/photos/b.jpg',
      outcome: { kind: 'opened', opened: 'session of /photos/b.jpg' },
    })
    expect(stepping.canStep).toEqual({ previous: true, next: false })
    expect(setStepStateMock).toHaveBeenLastCalledWith({ previous: true, next: false })
  })

  it.each([
    ['next', false, 'viewer.step.lastFile'],
    ['previous', false, 'viewer.step.firstFile'],
    ['next', true, 'viewer.step.lastSelected'],
    ['previous', true, 'viewer.step.firstSelected'],
  ] as const)(
    'says so at the %s end (of a selection: %s), and leaves the file on screen',
    async (direction, amongSelected, key) => {
      const { stepping, open, show } = setup()
      refuse({ kind: 'atEnd', amongSelected })

      await stepping.step(direction)

      expect(addToast).toHaveBeenCalledExactlyOnceWith(key, { level: 'info', id: 'viewer-step' })
      expect(open).not.toHaveBeenCalled()
      expect(show).not.toHaveBeenCalled()
      expect(stepping.canStep[direction]).toBe(false)
    },
  )

  it('takes the notice about the end down once a step goes the other way', async () => {
    const { stepping } = setup()
    refuse({ kind: 'atEnd', amongSelected: false })
    await stepping.step('next')
    expect(dismissToast).not.toHaveBeenCalled()

    answer('/photos/a.jpg')
    await stepping.step('previous')
    expect(dismissToast).toHaveBeenCalledExactlyOnceWith('viewer-step')
  })

  it('says so when no pane shows the folder anymore, and greys both ways', async () => {
    const { stepping, open } = setup()
    refuse({ kind: 'folderGone' })

    await stepping.step('next')

    expect(addToast).toHaveBeenCalledExactlyOnceWith('viewer.step.folderGone', { level: 'info', id: 'viewer-step' })
    expect(open).not.toHaveBeenCalled()
    expect(stepping.canStep).toEqual({ previous: false, next: false })
  })

  it('keeps quiet in a window that came from no folder', async () => {
    const { stepping } = setup()
    refuse({ kind: 'notStepping' })

    await stepping.step('next')

    expect(addToast).not.toHaveBeenCalled()
  })

  it('shows why a file won’t open, and steps on past it', async () => {
    const { stepping, open, show } = setup()
    const error = { viewerError: { kind: 'permissionDenied' } }
    open.mockRejectedValueOnce(error)
    answer('/photos/locked.jpg')
    answer('/photos/c.jpg')

    await stepping.step('next')
    await stepping.step('next')

    expect(show).toHaveBeenNthCalledWith(1, { path: '/photos/locked.jpg', outcome: { kind: 'refused', error } })
    expect(show).toHaveBeenNthCalledWith(2, expect.objectContaining({ path: '/photos/c.jpg' }))
  })

  it('two quick steps show only the second file, the first one’s open dropped by the backend', async () => {
    const { stepping, open, show } = setup()
    answer('/photos/b.jpg')
    answer('/photos/c.jpg')
    let abandonFirst: () => void = () => {}
    open.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          abandonFirst = () => {
            reject(Object.assign(new Error('cancelled'), { viewerError: { kind: 'cancelled' } }))
          }
        }),
    )

    const first = stepping.step('next')
    const second = stepping.step('next')
    await vi.waitFor(() => {
      expect(open).toHaveBeenCalledTimes(2)
    })
    abandonFirst()
    await Promise.all([first, second])

    expect(show).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ path: '/photos/c.jpg' }))
  })

  it('lets go of a file that opened after a newer step had moved on', async () => {
    const { stepping, open, show, discard } = setup()
    answer('/photos/b.jpg')
    answer('/photos/c.jpg')
    let openFirst: () => void = () => {}
    open.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          openFirst = () => {
            resolve('session of b')
          }
        }),
    )

    const first = stepping.step('next')
    const second = stepping.step('next')
    await second
    expect(stepping.openingPath).toBeNull()
    openFirst()
    await first

    expect(discard).toHaveBeenCalledExactlyOnceWith('session of b')
    expect(show).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ path: '/photos/c.jpg' }))
  })

  it('names the file it’s opening, for the pull bar', async () => {
    const { stepping, open } = setup()
    answer('/phone/b.jpg')
    open.mockImplementationOnce((path) => {
      expect(stepping.openingPath).toBe(path)
      return Promise.resolve('s')
    })

    await stepping.step('next')

    expect(open).toHaveBeenCalledOnce()
    expect(stepping.openingPath).toBeNull()
  })

  it('is on its way from the press until the file shows, so nothing else opens meanwhile', async () => {
    const { stepping, show } = setup()
    answer('/photos/b.jpg')
    show.mockImplementationOnce(() => {
      expect(stepping.stepping).toBe(true)
      return Promise.resolve()
    })

    const step = stepping.step('next')
    // Before the backend even answered which file is next.
    expect(stepping.stepping).toBe(true)
    await step

    expect(show).toHaveBeenCalledOnce()
    expect(stepping.stepping).toBe(false)
  })

  it('doesn’t move while the page is on its way elsewhere', async () => {
    const { stepping } = setup({ isBusy: () => true })

    await stepping.step('next')

    expect(stepMock).not.toHaveBeenCalled()
  })

  it('asks which ways are open, and pushes them to the shared bar only from the viewer in front', async () => {
    const { stepping } = setup()
    vi.spyOn(document, 'hasFocus').mockReturnValue(false)

    await stepping.refresh()
    expect(stepping.canStep).toEqual({ previous: false, next: true })
    expect(setStepStateMock).not.toHaveBeenCalled()

    await stepping.refresh({ force: true })
    expect(setStepStateMock).toHaveBeenCalledExactlyOnceWith({ previous: false, next: true })
  })
})

describe('stepForKey', () => {
  const key = (k: string, mods: KeyboardEventInit = {}) => new KeyboardEvent('keydown', { key: k, ...mods })

  it('N goes on, P goes back, and nothing else steps', () => {
    expect(stepForKey(key('n'))).toBe('next')
    expect(stepForKey(key('p'))).toBe('previous')
    expect(stepForKey(key('n', { ctrlKey: true }))).toBeNull()
    expect(stepForKey(key('n', { isComposing: true }))).toBeNull()
    expect(stepForKey(key('ArrowRight'))).toBeNull()
  })
})
