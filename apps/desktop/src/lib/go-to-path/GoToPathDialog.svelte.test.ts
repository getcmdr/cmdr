import { describe, it, expect, vi, beforeEach } from 'vitest'
import { mount, tick, type ComponentProps } from 'svelte'

const {
  getRecentPathsListMock,
  loadRecentPathsMock,
  removeRecentPathMock,
  readClipboardTextMock,
  resolveGoToPathMock,
  readSchemeInputMock,
  findFoldersByNameMock,
  forgetFolderVisitsMock,
  completeTypedPathMock,
  stopPathCompletionMock,
} = vi.hoisted(() => ({
  completeTypedPathMock: vi.fn<(asked: { input: string; ask: string; question: string }) => Promise<unknown>>(),
  stopPathCompletionMock: vi.fn(() => Promise.resolve()),
  findFoldersByNameMock: vi.fn<(...args: unknown[]) => Promise<unknown>>(),
  forgetFolderVisitsMock: vi.fn(() => Promise.resolve(true)),
  readSchemeInputMock: vi.fn<() => Promise<unknown>>(() => Promise.resolve(null)),
  getRecentPathsListMock: vi.fn<() => { id: string; path: string; timestamp: number }[]>(() => []),
  loadRecentPathsMock: vi.fn(() => Promise.resolve()),
  removeRecentPathMock: vi.fn(() => Promise.resolve()),
  readClipboardTextMock: vi.fn<() => Promise<string | null>>(() => Promise.resolve(null)),
  resolveGoToPathMock: vi.fn<() => Promise<unknown>>(() =>
    Promise.resolve({ status: 'ok', data: { kind: 'invalid', reason: 'empty' } }),
  ),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  readClipboardTextToGoTo: readClipboardTextMock,
  resolveGoToPath: resolveGoToPathMock,
  findFoldersByName: findFoldersByNameMock,
  forgetFolderVisits: forgetFolderVisitsMock,
  completeTypedPath: completeTypedPathMock,
  stopPathCompletion: stopPathCompletionMock,
  getHomeFolder: vi.fn(() => Promise.resolve('/Users/test_user_1')),
  // `./go-to-path` now pulls in the explorer store (focused-pane reads), whose
  // default tab manager reads this constant.
  DEFAULT_VOLUME_ID: 'root',
}))

vi.mock('#lib/ipc/bindings.js', () => ({
  commands: { resolveGoToPath: resolveGoToPathMock },
}))

// The two sites in this component that resolve: the debounced preview and the
// clipboard prefill. Both must ask the intercept BEFORE the local resolver.
vi.mock('./scheme-intercept', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  readSchemeInput: readSchemeInputMock,
}))

vi.mock('./recent-paths-state.svelte', () => ({
  getRecentPathsList: getRecentPathsListMock,
  loadRecentPaths: loadRecentPathsMock,
  removeRecentPath: removeRecentPathMock,
}))

import GoToPathDialog from './GoToPathDialog.svelte'
import type { FoundPlace, GoToPathResolution, GoToText, PaneRows } from '#lib/ipc/bindings.js'

type DialogProps = ComponentProps<typeof GoToPathDialog>
type GoFn = (input: string, readAs: GoToText) => Promise<GoToPathResolution | undefined>

/** Drain the microtask + Svelte tick queue enough for the onMount async chain. */
async function flush(times = 8): Promise<void> {
  for (let i = 0; i < times; i++) {
    await Promise.resolve()
    await tick()
  }
}

/** A typed `onGo` mock that always resolves to `resolution`. */
function goMock(resolution: GoToPathResolution): ReturnType<typeof vi.fn<GoFn>> {
  return vi.fn<GoFn>(() => Promise.resolve(resolution))
}

function setup(
  overrides: {
    baseDir?: string
    getPaneRows?: () => PaneRows | null
    canSearchFiles?: boolean
    onGo?: ReturnType<typeof vi.fn<GoFn>>
    onCancel?: () => void
    onSearchFiles?: (text: string) => void
  } = {},
) {
  const onGo = overrides.onGo ?? goMock({ kind: 'directory', path: '/x', crossedLink: false })
  const onCancel = overrides.onCancel ?? vi.fn()
  const target = document.createElement('div')
  document.body.appendChild(target)
  const onSearchFiles = overrides.onSearchFiles ?? vi.fn()
  const props: DialogProps = {
    baseDir: overrides.baseDir ?? '/home/me',
    getPaneRows: overrides.getPaneRows ?? (() => null),
    canSearchFiles: overrides.canSearchFiles ?? true,
    onGo,
    onCancel,
    onSearchFiles,
  }
  mount(GoToPathDialog, { target, props })
  return {
    target,
    onGo,
    onCancel,
    onSearchFiles,
    cleanup: () => {
      target.remove()
    },
  }
}

const place = (path: string, extra: Partial<FoundPlace> = {}): FoundPlace => ({
  path,
  kind: 'folder',
  name: [{ text: path.slice(path.lastIndexOf('/') + 1), matched: false }],
  parent: [{ text: path.slice(0, path.lastIndexOf('/')), matched: false }],
  digit: null,
  visited: false,
  here: false,
  ...extra,
})

const answer = (rows: FoundPlace[], more = false) => ({ rows, more, visitsPending: false })

function type(target: HTMLElement, text: string): HTMLInputElement {
  const input = target.querySelector('input') as HTMLInputElement
  input.value = text
  input.dispatchEvent(new Event('input', { bubbles: true }))
  return input
}

const press = (el: Element, key: string) =>
  el.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))

/** The rows' texts, the highlighted one with a `>`. */
const shown = (target: HTMLElement) =>
  [...target.querySelectorAll('[role="option"]')].map(
    (row) => (row.getAttribute('aria-selected') === 'true' ? '>' : '') + row.textContent.replaceAll(/\s+/g, ' ').trim(),
  )

/** Waits for the debounced preview to land; `landed` asserts on what it put on screen. */
async function waitForPreview(landed: () => void): Promise<void> {
  await vi.waitFor(landed, { timeout: 4000 })
}

describe('GoToPathDialog', () => {
  beforeEach(() => {
    getRecentPathsListMock.mockReset().mockReturnValue([])
    loadRecentPathsMock.mockReset().mockResolvedValue(undefined)
    removeRecentPathMock.mockReset().mockResolvedValue(undefined)
    findFoldersByNameMock.mockReset().mockResolvedValue(answer([]))
    forgetFolderVisitsMock.mockClear()
    completeTypedPathMock.mockReset().mockResolvedValue({ kind: 'nothing' })
    stopPathCompletionMock.mockClear()
    readClipboardTextMock.mockReset().mockResolvedValue(null)
    readSchemeInputMock.mockReset().mockResolvedValue(null)
    resolveGoToPathMock.mockReset().mockResolvedValue({ status: 'ok', data: { kind: 'invalid', reason: 'empty' } })
  })

  it('disables "Go" when the box is empty, enables it once typed', async () => {
    const { target, cleanup } = setup()
    await tick()
    const goButton = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Go')
    expect(goButton?.disabled).toBe(true)

    const input = target.querySelector('input') as HTMLInputElement
    input.value = '/tmp'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    expect(goButton?.disabled).toBe(false)
    cleanup()
  })

  it('renders up to the recents with digit chips (1..9, 0)', async () => {
    getRecentPathsListMock.mockReturnValue(
      Array.from({ length: 11 }, (_, i) => ({ id: `id${String(i)}`, path: `/p${String(i)}`, timestamp: i })),
    )
    const { target, cleanup } = setup()
    await tick()
    const rows = target.querySelectorAll('[role="option"]')
    expect(rows).toHaveLength(10) // cap 10
    const chips = [...target.querySelectorAll('.digit-chip')].map((c) => c.textContent)
    expect(chips).toEqual(['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'])
    cleanup()
  })

  it('clicking a recent row jumps and closes the dialog', async () => {
    getRecentPathsListMock.mockReturnValue([{ id: 'a', path: '/recent/one', timestamp: 1 }])
    const onGo = goMock({ kind: 'directory', path: '/recent/one', crossedLink: false })
    const { target, onCancel, cleanup } = setup({ onGo })
    await tick()
    const row = target.querySelector('[role="option"]') as HTMLElement
    row.click()
    await tick()
    await tick()
    expect(onGo).toHaveBeenCalledWith('/recent/one', 'listed')
    expect(onCancel).toHaveBeenCalled()
    cleanup()
  })

  it('says what the list is for while there are no recents', async () => {
    const { target, cleanup } = setup()
    await tick()
    expect(target.querySelector('.empty')?.textContent).toBe('Folders you open from here show up in this list.')
    cleanup()
  })

  it('an empty box highlights nothing, and ↓ picks a recent that Enter opens', async () => {
    getRecentPathsListMock.mockReturnValue([
      { id: 'a', path: '/first', timestamp: 1 },
      { id: 'b', path: '/Users/test_user_1/second', timestamp: 2 },
    ])
    const onGo = goMock({ kind: 'directory', path: '/x', crossedLink: false })
    const { target, cleanup } = setup({ onGo })
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    expect(shown(target)).toEqual(['1 /first', '2 ~/second'])
    press(input, 'Enter')
    expect(onGo).not.toHaveBeenCalled()

    press(input, 'ArrowDown')
    press(input, 'ArrowDown')
    await tick()
    expect(shown(target)).toEqual(['1 /first', '>2 ~/second'])
    press(input, 'ArrowDown')
    press(input, 'ArrowUp')
    press(input, 'Enter')
    await flush()
    expect(onGo).toHaveBeenCalledExactlyOnceWith('/Users/test_user_1/second', 'listed')
    cleanup()
  })

  /** A digit is text now: `2024` is a folder's name. The backend puts the recent first. */
  it('a digit goes into the box instead of jumping', async () => {
    getRecentPathsListMock.mockReturnValue([{ id: 'a', path: '/first', timestamp: 1 }])
    findFoldersByNameMock.mockResolvedValue(answer([place('/r/first', { digit: 1 }), place('/v/1', { visited: true })]))
    const onGo = goMock({ kind: 'directory', path: '/r/first', crossedLink: false })
    const { target, cleanup } = setup({ onGo })
    await tick()
    const input = target.querySelector('input') as HTMLInputElement
    expect(press(input, '1')).toBe(true)
    expect(onGo).not.toHaveBeenCalled()

    type(target, '1')
    await flush()
    expect(shown(target)[0]).toBe('>1 first /r')
    press(input, 'Enter')
    await flush()
    expect(onGo).toHaveBeenCalledExactlyOnceWith('/r/first', 'listed')
    cleanup()
  })

  describe('with a folder name typed', () => {
    const lantern = place('/a/lantern', {
      visited: true,
      name: [
        { text: 'lant', matched: true },
        { text: 'ern', matched: false },
      ],
    })

    it("asks for the pane's folder, marks the match, and names the search row last", async () => {
      findFoldersByNameMock.mockResolvedValue(answer([lantern, place('/a/b', { here: true })]))
      const { target, cleanup } = setup({ baseDir: '/a/b' })
      type(target, ' lant ')
      await flush()
      expect(findFoldersByNameMock).toHaveBeenCalledExactlyOnceWith({
        input: 'lant',
        baseDir: '/a/b',
        namedHere: { kind: 'invalid', reason: 'empty' },
        pane: null,
        places: [],
        wait: false,
      })
      expect(shown(target)).toEqual(['>lantern /a', 'b /a You’re here', 'Search files for “lant”…'])
      expect(target.querySelector('.name b')?.textContent).toBe('lant')
      cleanup()
    })

    it('asks about the rows the pane shows at that letter', async () => {
      let listingId = 'first'
      const { target, cleanup } = setup({ getPaneRows: () => ({ listingId, volumeId: 'root', includeHidden: true }) })
      type(target, 'l')
      await flush()
      listingId = 'second'
      type(target, 'la')
      await flush()
      expect(findFoldersByNameMock.mock.calls.map(([asked]) => (asked as { pane: unknown }).pane)).toEqual([
        { listingId: 'first', volumeId: 'root', includeHidden: true },
        { listingId: 'second', volumeId: 'root', includeHidden: true },
      ])
      cleanup()
    })

    it('keeps the box as the focused element and names the highlighted row in it', async () => {
      findFoldersByNameMock.mockResolvedValue(answer([lantern, place('/a/b')]))
      const { target, cleanup } = setup()
      const input = type(target, 'lant')
      await flush()
      const active = () =>
        target.querySelector(`#${input.getAttribute('aria-activedescendant') ?? 'none'}`)?.textContent
      expect(active()).toContain('lantern')
      const before = input.getAttribute('aria-activedescendant')
      press(input, 'ArrowDown')
      await tick()
      expect(active()).toContain('b')
      expect(document.activeElement).toBe(input)

      // The same place in a new list has to be news to a screen reader.
      type(target, 'lante')
      await flush()
      expect(input.getAttribute('aria-activedescendant')).not.toBe(before)
      cleanup()
    })

    it('with no match says where it looked, and Enter searches files', async () => {
      const { target, onSearchFiles, onGo, cleanup } = setup()
      const input = type(target, 'xylophone')
      await flush()
      expect(target.querySelector('.empty')?.textContent).toBe('None of the folders this list knows match “xylophone”.')
      press(input, 'Enter')
      expect(onSearchFiles).toHaveBeenCalledExactlyOnceWith('xylophone')
      expect(onGo).not.toHaveBeenCalled()
      cleanup()
    })

    it('where files can’t be searched, says what it found and offers no search', async () => {
      const { target, onSearchFiles, cleanup } = setup({ canSearchFiles: false })
      const input = type(target, 'zzz')
      await flush()
      expect(target.textContent).toContain('match “zzz”')
      expect(shown(target)).toEqual([])
      expect(input.getAttribute('aria-controls')).toBe('go-to-path-list')
      const go = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Go')
      expect(go?.disabled).toBe(true)
      press(input, 'Enter')
      await flush()
      expect(onSearchFiles).not.toHaveBeenCalled()
      cleanup()
    })

    it('says nothing about a match while the visits are still coming', async () => {
      findFoldersByNameMock
        .mockResolvedValueOnce({ ...answer([]), visitsPending: true })
        .mockReturnValueOnce(new Promise(() => {}))
      const { target, onSearchFiles, cleanup } = setup()
      const input = type(target, 'lant')
      await flush()
      const line = () => target.querySelector('#go-to-path-hint')?.textContent.trim()
      expect(target.querySelector('.empty')).toBeNull()
      expect(line()).toBe('Looking for more folders…')
      press(input, 'Enter')
      await tick()
      expect(line()).toBe('Going there as soon as the folder names are in…')
      expect(onSearchFiles).not.toHaveBeenCalled()
      cleanup()
    })

    it('has an × on the picked visited row alone, a clock on the others', async () => {
      findFoldersByNameMock.mockResolvedValue(
        answer([lantern, place('/a/lantern-2', { visited: true }), place('/a/x')]),
      )
      const { target, onGo, cleanup } = setup()
      const input = type(target, 'lant')
      await flush()
      const buttons = () => [...target.querySelectorAll<HTMLButtonElement>('.remove-button')]
      const clocks = () =>
        [...target.querySelectorAll('[role="option"]')].map((row) => row.querySelector('.end svg') !== null)
      expect(buttons().map((b) => b.getAttribute('aria-label'))).toEqual(['Forget visits to this folder'])
      expect(buttons()[0].tabIndex).toBe(0)
      expect(clocks()).toEqual([false, true, false, false])
      press(input, 'ArrowDown')
      await tick()
      expect(clocks()).toEqual([true, false, false, false])

      findFoldersByNameMock.mockResolvedValue(answer([lantern]))
      buttons()[0].click()
      await flush()
      expect(forgetFolderVisitsMock).toHaveBeenCalledExactlyOnceWith('/a/lantern-2')
      expect(shown(target)).toEqual(['>lantern /a', 'Search files for “lant”…'])
      expect(document.activeElement).toBe(input)
      expect(onGo).not.toHaveBeenCalled()
      cleanup()
    })

    it('a double-click on an × forgets one folder, not the next one that slid under the pointer', async () => {
      findFoldersByNameMock.mockResolvedValue(
        answer([place('/a/lantern-1', { visited: true }), place('/a/lantern-2', { visited: true })]),
      )
      const { target, cleanup } = setup()
      await flush()
      type(target, 'lant')
      await flush()
      const click = (detail: number) =>
        target.querySelector('.remove-button')?.dispatchEvent(new MouseEvent('click', { bubbles: true, detail }))

      findFoldersByNameMock.mockResolvedValue(answer([place('/a/lantern-2', { visited: true })]))
      click(1)
      await flush()
      click(2)
      await flush()
      expect(forgetFolderVisitsMock).toHaveBeenCalledExactlyOnceWith('/a/lantern-1')

      // A click of its own still works.
      click(1)
      await flush()
      expect(forgetFolderVisitsMock).toHaveBeenLastCalledWith('/a/lantern-2')
      cleanup()
    })

    it('shows a shortened name or folder whole in a tooltip', async () => {
      vi.useFakeTimers()
      findFoldersByNameMock.mockResolvedValue(answer([place('/a/deep/down/lantern')]))
      const { target, cleanup } = setup()
      type(target, 'lant')
      await flush()
      for (const [selector, whole] of [
        ['.name', 'lantern'],
        ['.where', '/a/deep/down'],
      ]) {
        const cell = target.querySelector(selector) as HTMLElement
        // The test DOM lays nothing out, so the overflow has to be stated.
        Object.defineProperty(cell, 'scrollWidth', { value: 200 })
        Object.defineProperty(cell, 'clientWidth', { value: 100 })
        // A key press keeps tooltips away until the pointer moves.
        cell.dispatchEvent(new MouseEvent('mousemove', { bubbles: true, clientX: 5, clientY: 5 }))
        cell.dispatchEvent(new MouseEvent('mouseenter'))
        vi.advanceTimersByTime(2000)
        expect(document.querySelector('.cmdr-tooltip.visible')?.textContent).toBe(whole)
        cell.dispatchEvent(new MouseEvent('mouseleave'))
        vi.advanceTimersByTime(2000)
      }
      vi.useRealTimers()
      cleanup()
    })

    it('a pointer that rests while the list changes picks nothing, a moving one does', async () => {
      findFoldersByNameMock.mockResolvedValue(answer([place('/a/x'), place('/a/y')]))
      const { target, cleanup } = setup()
      type(target, 'a')
      await flush()
      const second = target.querySelectorAll('[role="option"]')[1]
      const moveTo = (x: number) =>
        second.dispatchEvent(new MouseEvent('mousemove', { bubbles: true, clientX: x, clientY: 5 }))
      moveTo(10)
      moveTo(10)
      await tick()
      expect(shown(target)[0]).toBe('>x /a')
      moveTo(11)
      await tick()
      expect(shown(target)[1]).toBe('>y /a')
      cleanup()
    })

    it('tells a screen reader how much there is, once the list rests', async () => {
      const said = () => document.querySelector('[data-live-announcer]')?.textContent
      findFoldersByNameMock.mockResolvedValue(answer([place('/a/x'), place('/a/y')]))
      const { target, cleanup } = setup()
      type(target, 'a')
      await vi.waitFor(
        () => {
          expect(said()).toBe('2 results')
        },
        { timeout: 4000 },
      )
      findFoldersByNameMock.mockResolvedValue(answer([place('/a/x')], true))
      type(target, 'ab')
      await vi.waitFor(
        () => {
          expect(said()).toBe('More than 1 result')
        },
        { timeout: 4000 },
      )
      cleanup()
    })
  })

  it('a path shows the one place it leads to, and Enter goes by the text', async () => {
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'directory', path: '/Users/test_user_1/Documents', crossedLink: false },
    })
    const onGo = goMock({ kind: 'directory', path: '/Users/test_user_1/Documents', crossedLink: false })
    const { target, cleanup } = setup({ onGo })
    await flush()
    const input = type(target, '~/Documents')
    await waitForPreview(() => {
      expect(shown(target)).toEqual(['>Documents ~'])
    })
    expect(findFoldersByNameMock).not.toHaveBeenCalled()

    // More typed: the row is for older text until the next answer, so nothing is highlighted.
    type(target, '~/Documents/x')
    await tick()
    expect(shown(target)).toEqual(['Documents ~'])
    press(input, 'Enter')
    await flush()
    expect(onGo).toHaveBeenCalledExactlyOnceWith('~/Documents/x', 'path')
    cleanup()
  })

  it('⌘G again puts the focus back into the box', async () => {
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    const cancel = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Cancel')
    cancel?.focus()
    // Vitest runs as Linux, where the command is Ctrl+G.
    cancel?.dispatchEvent(new KeyboardEvent('keydown', { key: 'g', ctrlKey: true, bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(input)
    cleanup()
  })

  it('⌘G again selects the text, so the next letter starts over', async () => {
    const { target, cleanup } = setup()
    await flush()
    const input = type(target, 'lantern')
    input.setSelectionRange(7, 7)
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'g', ctrlKey: true, bubbles: true, cancelable: true }))
    expect([input.selectionStart, input.selectionEnd]).toEqual([0, 7])
    cleanup()
  })

  it('the remove button removes the entry without jumping', async () => {
    getRecentPathsListMock.mockReturnValue([{ id: 'a', path: '/first', timestamp: 1 }])
    const onGo = goMock({ kind: 'directory', path: '/x', crossedLink: false })
    const { target, cleanup } = setup({ onGo })
    await tick()
    const removeButton = target.querySelector('.remove-button') as HTMLButtonElement
    removeButton.click()
    await tick()
    expect(removeRecentPathMock).toHaveBeenCalledWith('a')
    expect(onGo).not.toHaveBeenCalled()
    cleanup()
  })

  it("the picked row's remove button is keyboard-reachable and operable", async () => {
    getRecentPathsListMock.mockReturnValue([{ id: 'a', path: '/first', timestamp: 1 }])
    const onGo = goMock({ kind: 'directory', path: '/x', crossedLink: false })
    const { target, cleanup } = setup({ onGo })
    await tick()
    const removeButton = target.querySelector('.remove-button') as HTMLButtonElement
    // Tab reaches the × of the row ↑ and ↓ picked, and skips the others'.
    expect(removeButton.tabIndex).toBe(-1)
    press(target.querySelector('input') as HTMLInputElement, 'ArrowDown')
    await tick()
    expect(removeButton.tabIndex).toBe(0)
    expect(removeButton.getAttribute('aria-label')).toBe('Remove from list')
    // Enter/Space on a focused native button fire a `click`; simulate that path.
    removeButton.focus()
    expect(target.contains(document.activeElement)).toBe(true)
    removeButton.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await tick()
    expect(removeRecentPathMock).toHaveBeenCalledWith('a')
    expect(onGo).not.toHaveBeenCalled()
    cleanup()
  })

  it('Enter confirms: jumps and closes on a directory outcome', async () => {
    const onGo = goMock({ kind: 'directory', path: '/typed', crossedLink: false })
    const { target, onCancel, cleanup } = setup({ onGo })
    await tick()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = '/typed'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await tick()
    await tick()
    expect(onGo).toHaveBeenCalledWith('/typed', 'path')
    expect(onCancel).toHaveBeenCalled()
    cleanup()
  })

  /**
   * ❗ The dialog closes FIRST, and only then does the sheet open: a sheet opened
   * behind a dialog that was still up sat under it, covered, and the close then
   * handed focus back to the pane from under the sheet.
   */
  it('Enter on a server address closes the dialog, then opens the sheet', async () => {
    const order: string[] = []
    const openSheet = vi.fn(() => {
      order.push('sheet')
      return Promise.resolve()
    })
    const onGo = vi.fn<GoFn>(() => Promise.resolve({ kind: 'handed_off', openSheet } as never))
    const onCancel = vi.fn(() => order.push('closed'))
    const { target, cleanup } = setup({ onGo, onCancel })
    await tick()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = 'smb://localhost:11481/private'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await flush()
    expect(order).toEqual(['closed', 'sheet'])
    cleanup()
  })

  it('Enter on an invalid outcome keeps the dialog open', async () => {
    const onGo = goMock({ kind: 'invalid', reason: 'empty' })
    const { target, onCancel, cleanup } = setup({ onGo })
    await tick()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = '/???'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
    await tick()
    await tick()
    expect(onGo).toHaveBeenCalled()
    expect(onCancel).not.toHaveBeenCalled()
    cleanup()
  })

  it('prefills the box from a clipboard path that resolves to a real target', async () => {
    readClipboardTextMock.mockResolvedValue('/Users/me/Documents')
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'directory', path: '/Users/me/Documents', crossedLink: false },
    })
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    expect(input.value).toBe('/Users/me/Documents')
    cleanup()
  })

  it('previews what a pasted server address will do, and asks no local resolver', async () => {
    readSchemeInputMock.mockResolvedValue({ kind: 'add', address: 'smb://testnas' })
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = 'smb://testnas'
    input.dispatchEvent(new Event('input', { bubbles: true }))

    // ❗ "Adds a server", ❌ never "this path doesn't exist": the local resolver
    // would say the second about an address that is about to work.
    await waitForPreview(() => {
      expect(target.textContent).toContain('Adds a server')
    })
    expect(resolveGoToPathMock).not.toHaveBeenCalled()
    cleanup()
  })

  /**
   * ❗ The two preview lines are two different pieces of news. "Adds a server" and
   * "Opens {name}" say the box holds something that WORKS; the nearest-ancestor
   * line says it does not name what the pane will land on. Painting the first
   * one in the warning colour tells a person the good outcome is a problem.
   */
  it('previews a server address neutrally, and keeps the warning tone for a path that misses', async () => {
    readSchemeInputMock.mockResolvedValue({ kind: 'add', address: 'smb://testnas' })
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = 'smb://testnas'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await waitForPreview(() => {
      expect(target.querySelector('#go-to-path-hint')?.textContent).toContain('Adds a server')
    })

    const schemeHint = target.querySelector('#go-to-path-hint') as HTMLElement
    expect(schemeHint.classList.contains('warning')).toBe(false)

    // The same slot, for a path the resolver could only answer with an ancestor.
    readSchemeInputMock.mockResolvedValue(null)
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'nearestAncestor', requested: '/nope/missing', ancestorDir: '/' },
    })
    input.value = '/nope/missing'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await waitForPreview(() => {
      expect(target.querySelector('#go-to-path-hint')?.classList.contains('warning')).toBe(true)
    })

    // The home folder reads as `~`, as in the box and the row.
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'nearestAncestor', requested: '~/x/missing', ancestorDir: '/Users/test_user_1/x' },
    })
    input.value = '~/x/missing'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await waitForPreview(() => {
      expect(target.querySelector('#go-to-path-hint')?.textContent).toContain('The closest place to go is ~/x.')
    })
    cleanup()
  })

  /** A `..` past a link leads beside the link's target, so the box's text alone misleads:
   * the line names where it really goes, neutrally (the path exists). A plain hit says nothing. */
  it('names where a `..` past a link really leads, and stays quiet for a plain folder', async () => {
    readSchemeInputMock.mockResolvedValue(null)
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'directory', path: '/real/y', crossedLink: true },
    })
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    input.value = '/x/link/../y'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await waitForPreview(() => {
      expect(target.querySelector('#go-to-path-hint')?.textContent).toContain('/real/y')
    })
    expect(target.querySelector('#go-to-path-hint')?.classList.contains('warning')).toBe(false)

    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'directory', path: '/x/y', crossedLink: false },
    })
    input.value = '/x/y'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await waitForPreview(() => {
      expect(target.querySelector('#go-to-path-hint')?.textContent.trim()).toBe('')
    })
    cleanup()
  })

  it('prefills the box from a copied server address', async () => {
    readClipboardTextMock.mockResolvedValue('sftp://test_user_1@testnas.local:22/srv')
    readSchemeInputMock.mockResolvedValue({ kind: 'add', address: 'sftp://test_user_1@testnas.local:22/srv' })
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    // An address someone copied is exactly what this box was opened to paste.
    expect(input.value).toBe('sftp://test_user_1@testnas.local:22/srv')
    expect(resolveGoToPathMock).not.toHaveBeenCalled()
    cleanup()
  })

  it('does not prefill when the clipboard path does not exist', async () => {
    readClipboardTextMock.mockResolvedValue('/nope/missing')
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'nearestAncestor', requested: '/nope/missing', ancestorDir: '/' },
    })
    const { target, cleanup } = setup()
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    expect(input.value).toBe('')
    cleanup()
  })

  /** ↓ then Enter is quick, and the clipboard's path can take 2 s to check on a slow drive. */
  it('a clipboard path that comes late leaves a picked recent alone', async () => {
    getRecentPathsListMock.mockReturnValue([{ id: 'a', path: '/first', timestamp: 1 }])
    readClipboardTextMock.mockResolvedValue('/Users/test_user_1/Documents')
    let checked!: (answer: unknown) => void
    resolveGoToPathMock.mockReturnValue(new Promise((done) => (checked = done)))
    const onGo = goMock({ kind: 'directory', path: '/first', crossedLink: false })
    const { target, cleanup } = setup({ onGo })
    await flush()
    const input = target.querySelector('input') as HTMLInputElement
    press(input, 'ArrowDown')
    checked({ status: 'ok', data: { kind: 'directory', path: '/Users/test_user_1/Documents', crossedLink: false } })
    await flush()
    expect(input.value).toBe('')
    expect(shown(target)).toEqual(['>1 /first'])
    press(input, 'Enter')
    await flush()
    expect(onGo).toHaveBeenCalledExactlyOnceWith('/first', 'listed')
    cleanup()
  })

  it('a click on a row that is still for older text goes where the row says', async () => {
    resolveGoToPathMock.mockResolvedValue({
      status: 'ok',
      data: { kind: 'directory', path: '/a/older', crossedLink: false },
    })
    const { target, onGo, cleanup } = setup()
    await flush()
    type(target, '/a/older')
    await waitForPreview(() => {
      expect(shown(target)).toEqual(['>older /a'])
    })
    type(target, '/a/newer')
    await tick()
    target.querySelector<HTMLElement>('[role="option"]')?.click()
    await flush()
    expect(onGo).toHaveBeenCalledExactlyOnceWith('/a/older', 'path')
    cleanup()
  })

  /** `./src` means another folder once the pane has moved on, and Enter goes by the text. */
  it('a pane that navigates meanwhile takes the highlight off a path until it is read again', async () => {
    const lands = (path: string) =>
      resolveGoToPathMock.mockResolvedValue({ status: 'ok', data: { kind: 'directory', path, crossedLink: false } })
    const props = $state<DialogProps>({
      baseDir: '/one',
      getPaneRows: () => null,
      canSearchFiles: true,
      onGo: goMock({ kind: 'invalid', reason: '' }),
      onCancel: vi.fn(),
      onSearchFiles: vi.fn(),
    })
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(GoToPathDialog, { target, props })
    await flush()
    lands('/one/src')
    type(target, './src')
    await waitForPreview(() => {
      expect(shown(target)).toEqual(['>src /one'])
    })
    lands('/two/src')
    props.baseDir = '/two'
    await tick()
    expect(shown(target)).toEqual(['src /one'])
    await waitForPreview(() => {
      expect(shown(target)).toEqual(['>src /two'])
    })
    target.remove()
  })

  describe('Tab with a path typed', () => {
    const box = (target: HTMLElement) => target.querySelector('input') as HTMLInputElement
    const folder = (name: string) => ({
      path: `/Users/test_user_1/${name}`,
      name: [
        { text: name.slice(0, 2), matched: true },
        { text: name.slice(2), matched: false },
      ],
      text: `~/${name}/`,
    })
    const several = (text: string, names: string[], total = names.length) => ({
      kind: 'several',
      text,
      folders: names.map(folder),
      total,
    })
    const answers = (byText: Record<string, unknown>) =>
      completeTypedPathMock.mockImplementation(({ input }) => Promise.resolve(byText[input] ?? { kind: 'nothing' }))

    /** Presses Tab in the box. `true` when the box kept it for itself. */
    async function tab(target: HTMLElement): Promise<boolean> {
      const kept = !press(box(target), 'Tab')
      await flush()
      return kept
    }

    async function open(text: string, overrides: Parameters<typeof setup>[0] = {}) {
      const dialog = setup(overrides)
      await flush()
      box(dialog.target).focus()
      type(dialog.target, text)
      await flush()
      return dialog
    }

    it('fills in the one folder that fits, and the next Tab goes deeper', async () => {
      answers({
        '~/doc': { kind: 'filled', text: '~/Documents/' },
        '~/Documents/': { kind: 'filled', text: '~/Documents/2026/' },
      })
      const { target, cleanup } = await open('~/doc')
      expect(await tab(target)).toBe(true)
      expect(box(target).value).toBe('~/Documents/')
      expect(box(target).selectionStart).toBe('~/Documents/'.length)
      expect(document.activeElement).toBe(box(target))
      await vi.waitFor(() => {
        expect(target.textContent).toContain('~/Documents/ filled in')
      })
      await tab(target)
      expect(box(target).value).toBe('~/Documents/2026/')
      cleanup()
    })

    it('a filled-in folder never stands over what was said about the half-typed path', async () => {
      resolveGoToPathMock.mockResolvedValue({
        status: 'ok',
        data: { kind: 'nearestAncestor', requested: '~/doc', ancestorDir: '/Users/test_user_1' },
      })
      answers({ '~/doc': { kind: 'filled', text: '~/Documents/' } })
      const { target, cleanup } = await open('~/doc')
      const line = () => target.querySelector('#go-to-path-hint')?.textContent.trim()
      await vi.waitFor(() => {
        expect(line()).toContain('exist')
      })
      await tab(target)
      expect(box(target).value).toBe('~/Documents/')
      expect(line()).toBe('')
      expect(shown(target)).toEqual([])
      cleanup()
    })

    it('lists several without picking one, so Enter goes by the text', async () => {
      answers({ '~/d': several('~/Do', ['Documents', 'Downloads']) })
      const { target, onGo, cleanup } = await open('~/d')
      await tab(target)
      expect(box(target).value).toBe('~/Do')
      expect(shown(target)).toEqual(['Documents ~', 'Downloads ~'])
      press(box(target), 'Enter')
      await flush()
      expect(onGo).toHaveBeenCalledExactlyOnceWith('~/Do', 'path')
      cleanup()
    })

    it('↓ picks a folder: Enter goes there, Tab fills it in', async () => {
      answers({ '~/d': several('~/Do', ['Documents', 'Downloads']) })
      const { target, onGo, cleanup } = await open('~/d', { onGo: goMock({ kind: 'invalid', reason: 'stays open' }) })
      await tab(target)
      press(box(target), 'ArrowDown')
      press(box(target), 'ArrowDown')
      await flush()
      expect(shown(target)).toEqual(['Documents ~', '>Downloads ~'])
      press(box(target), 'Enter')
      await flush()
      expect(onGo).toHaveBeenCalledExactlyOnceWith('/Users/test_user_1/Downloads', 'listed')
      expect(await tab(target)).toBe(true)
      expect(box(target).value).toBe('~/Downloads/')
      expect(shown(target)).toEqual([])
      cleanup()
    })

    it('a click on a listed folder goes there', async () => {
      answers({ '~/d': several('~/Do', ['Documents', 'Downloads']) })
      const { target, onGo, cleanup } = await open('~/d')
      await tab(target)
      ;(target.querySelectorAll('[role="option"]')[1] as HTMLElement).click()
      await flush()
      expect(onGo).toHaveBeenCalledExactlyOnceWith('/Users/test_user_1/Downloads', 'listed')
      cleanup()
    })

    it('typing on narrows the list, and a text none of them fits takes it away', async () => {
      answers({ '~/d': several('~/Do', ['Documents', 'Downloads']), '~/Dow': several('~/Dow', ['Downloads']) })
      const { target, cleanup } = await open('~/d')
      await tab(target)
      type(target, '~/Dow')
      await flush()
      expect(completeTypedPathMock).toHaveBeenLastCalledWith(expect.objectContaining({ input: '~/Dow', ask: 'narrow' }))
      expect(shown(target)).toEqual(['Downloads ~'])
      type(target, '~/Dowx')
      await flush()
      expect(shown(target)).toEqual([])
      cleanup()
    })

    it('says how many there are when the list is longer than it shows', async () => {
      answers({ '~/d': several('~/Do', ['Documents', 'Downloads'], 1234) })
      const { target, cleanup } = await open('~/d')
      await tab(target)
      expect(target.querySelector('#go-to-path-hint')?.textContent).toContain(
        '2 of 1,234 folders. Keep typing to narrow them down.',
      )
      cleanup()
    })

    it('completes a name with a folder in front of it, and its list goes back to the names', async () => {
      answers({ 'src/l': several('src/l', ['lib', 'locales']) })
      findFoldersByNameMock.mockResolvedValue(answer([place('/Users/test_user_1/src/lib')]))
      const { target, cleanup } = await open('src/l')
      await tab(target)
      expect(shown(target)).toEqual(['lib ~', 'locales ~'])
      type(target, 'src/lx')
      await flush()
      expect(findFoldersByNameMock).toHaveBeenLastCalledWith(expect.objectContaining({ input: 'src/lx' }))
      expect(shown(target)[0]).toContain('>lib')
      cleanup()
    })

    it('leaves the box when nothing fits', async () => {
      const { target, cleanup } = await open('~/x')
      expect(await tab(target)).toBe(true)
      expect(document.activeElement?.textContent).toContain('Cancel')
      expect(box(target).value).toBe('~/x')
      cleanup()
    })

    it.each(['', 'docs', '.config', 'sftp://testnas.local/a'])('is no Tab of the box’s with %j in it', async (text) => {
      const { target, cleanup } = await open(text)
      expect(await tab(target)).toBe(false)
      expect(completeTypedPathMock).not.toHaveBeenCalled()
      cleanup()
    })

    it('⇧Tab is never the box’s', async () => {
      const { target, cleanup } = await open('~/d')
      box(target).dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true }))
      await flush()
      expect(completeTypedPathMock).not.toHaveBeenCalled()
      cleanup()
    })

    it('says so when the drive doesn’t answer, and the next Tab leaves', async () => {
      answers({ '~/d': { kind: 'noAnswer' } })
      const { target, cleanup } = await open('~/d')
      await tab(target)
      expect(document.activeElement).toBe(box(target))
      expect(target.querySelector('#go-to-path-hint')?.textContent).toContain('This folder didn’t answer in time.')
      expect(await tab(target)).toBe(false)
      cleanup()
    })

    it('an Enter that waits for its row isn’t lost to a Tab’s late answer', async () => {
      let found: (value: unknown) => void = () => {}
      let late: (value: unknown) => void = () => {}
      findFoldersByNameMock.mockReturnValue(new Promise((done) => (found = done)))
      completeTypedPathMock.mockReturnValueOnce(new Promise((done) => (late = done)))
      const { target, onGo, cleanup } = await open('src/li')
      await tab(target)
      press(box(target), 'Enter')
      late({ kind: 'filled', text: 'src/lib/' })
      await flush()
      found(answer([place('/home/me/src/lib')]))
      await flush()
      expect(box(target).value).toBe('src/li')
      expect(onGo).toHaveBeenCalledExactlyOnceWith('/home/me/src/lib', 'listed')
      cleanup()
    })

    it('a slow answer never touches what was typed meanwhile', async () => {
      let late: (value: unknown) => void = () => {}
      completeTypedPathMock.mockReturnValueOnce(new Promise((done) => (late = done)))
      const { target, cleanup } = await open('~/d')
      await tab(target)
      type(target, '~/mu')
      await flush()
      expect(stopPathCompletionMock).toHaveBeenCalledOnce()
      late({ kind: 'filled', text: '~/Documents/' })
      await flush()
      expect(box(target).value).toBe('~/mu')
      expect(document.activeElement).toBe(box(target))
      cleanup()
    })
  })
})
