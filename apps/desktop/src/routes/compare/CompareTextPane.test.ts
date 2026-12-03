/**
 * The text pane end to end over a mocked session: both layouts draw the fake diff, the view
 * options menu re-lays out through `compareSetView` (with the v1 rules on folds and overtaken
 * answers), "Align changes" switches layouts in place, and the change keys and buttons walk the
 * changes one at a time and announce where they land.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'

const mocks = vi.hoisted(() => ({
  getLines: vi.fn(),
  getSegments: vi.fn(),
  setView: vi.fn(),
  findChange: vi.fn(),
  setting: { aligned: false },
}))

vi.mock('#lib/tauri-commands/index.js', async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  compareGetLines: mocks.getLines,
  compareGetSegments: mocks.getSegments,
  compareSetView: mocks.setView,
  compareFindChange: mocks.findChange,
}))

vi.mock('./compare-layout-pref', () => ({
  readAlignChanges: () => mocks.setting.aligned,
  writeAlignChanges: (on: boolean) => {
    mocks.setting.aligned = on
  },
}))

import CompareTextPane from './CompareTextPane.svelte'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import {
  DEFAULT_COMPARE_VIEW,
  type CompareAxis,
  type CompareChangeTarget,
  type CompareLayout,
  type CompareSide,
} from '#lib/tauri-commands/index.js'
import { answerFindChange, answerLines, answerSegments, fakeDiff, openResultOf } from './compare-test-fixtures'

/** Change 1 inserts at left row 3, change 2 modifies left rows 30–31, change 3 deletes left rows 120–122; a fold at left 60 (id 60). */
const diff = fakeDiff([
  { kind: 'equal', left: 3, right: 3 },
  { kind: 'inserted', left: 0, right: 2 },
  { kind: 'equal', left: 27, right: 27 },
  { kind: 'modified', left: 2, right: 1 },
  { kind: 'equal', left: 28, right: 28 },
  { kind: 'fold', left: 1, right: 1, hidden: 40 },
  { kind: 'equal', left: 59, right: 59 },
  { kind: 'deleted', left: 3, right: 0 },
  { kind: 'equal', left: 200, right: 200 },
])

let heightSpy: { mockRestore: () => void }

beforeEach(() => {
  document.body.innerHTML = ''
  _setLocaleForTests('en-US')
  for (const mock of [mocks.getLines, mocks.getSegments, mocks.setView, mocks.findChange]) mock.mockReset()
  mocks.setting.aligned = false
  mocks.getLines.mockImplementation((_s: string, side: CompareSide, from: number, count: number) =>
    answerLines(diff, side, from, count),
  )
  mocks.getSegments.mockImplementation((_s: string, axis: CompareAxis, from: number, to: number) =>
    answerSegments(diff, axis, from, to),
  )
  mocks.findChange.mockImplementation((_s: string, axis: CompareAxis, from: number, forward: boolean) =>
    answerFindChange(diff, axis, from, forward),
  )
  // jsdom lays nothing out: give the scrollers a viewport (17 rows of 18 px under a 12 px strip).
  heightSpy = vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(318)
})

afterEach(() => {
  heightSpy.mockRestore()
  _setLocaleForTests(null)
})

async function mountPane(layout: CompareLayout = diff.layout) {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const instance = mount(CompareTextPane, { target, props: { result: openResultOf(layout) } })
  await vi.waitFor(() => {
    expect(target.querySelector('.cell[data-kind="equal"] .text')).not.toBeNull()
  })
  return { target, instance }
}

const count = (target: HTMLElement) => target.querySelector('[data-compare-count]')?.textContent.trim()
const position = (target: HTMLElement) => target.querySelector('[data-compare-position]')?.textContent.trim()
const announced = (target: HTMLElement) => target.querySelector('[data-live-announcer]')?.textContent

const MENU_VALUES: Record<string, string> = {
  'Ignore whitespace': 'ignoreWhitespace',
  'Ignore line endings': 'ignoreLineEndings',
  'Show all lines': 'showAll',
  'Align changes': 'alignChanges',
}

/** Opens the gear menu and waits for the row labelled `label`. */
async function openRow(target: HTMLElement, label: string): Promise<HTMLElement> {
  target.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]')?.click()
  let found: HTMLElement | null = null
  await vi.waitFor(() => {
    found = document.querySelector<HTMLElement>(`[data-menu-row="${MENU_VALUES[label]}"]`)
    expect(found?.textContent).toContain(label)
  })
  return found as unknown as HTMLElement
}

/** Opens the gear menu and picks the row labelled `label`. */
async function pick(target: HTMLElement, label: string): Promise<void> {
  ;(await openRow(target, label)).click()
  await tick()
}

/** Whether the menu row labelled `label` reads as checked (opens the menu, then closes it). */
async function checked(label: string, target: HTMLElement): Promise<boolean> {
  const row = await openRow(target, label)
  const state = row.getAttribute('aria-checked') === 'true'
  target.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]')?.click()
  await tick()
  return state
}

/** Scrolls the left side to the fold row and waits for its button. */
async function scrollToFold(target: HTMLElement): Promise<void> {
  const left = target.querySelectorAll('[data-compare-scroller]')[0] as HTMLElement
  left.scrollTop = 58 * 18
  left.dispatchEvent(new Event('scroll'))
  await vi.waitFor(() => {
    expect(target.querySelector('button.fold-label')?.textContent).toBe('40 unchanged lines')
  })
}

const pressNext = (target: HTMLElement) =>
  target
    .querySelector('.compare-text-pane')
    ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true, cancelable: true }))

describe('CompareTextPane: connected layout', () => {
  it('heads each side with its filename and encoding, and counts the differences', async () => {
    const { target, instance } = await mountPane()

    const headers = target.querySelectorAll('.file-header')
    expect(headers[0].textContent).toContain('left_file.txt')
    expect(headers[1].textContent).toContain('right_file.txt')
    expect(headers[1].textContent).toContain('Windows-1252')
    expect(count(target)).toBe('3 differences')
    expect(target.querySelectorAll('[data-compare-scroller]')).toHaveLength(2)
    await unmount(instance)
  })

  it('takes focus on open, so the change keys work before any click', async () => {
    const { target, instance } = await mountPane()

    await vi.waitFor(() => {
      expect(target.querySelector('.compare-scroller')?.contains(document.activeElement)).toBe(true)
    })
    await unmount(instance)
  })

  it('says there are no differences, and dims the change buttons, when nothing differs', async () => {
    const same = fakeDiff([{ kind: 'equal', left: 5, right: 5 }])
    mocks.getLines.mockImplementation((_s: string, side: CompareSide, from: number, n: number) =>
      answerLines(same, side, from, n),
    )
    mocks.getSegments.mockImplementation((_s: string, axis: CompareAxis, from: number, to: number) =>
      answerSegments(same, axis, from, to),
    )
    const { target, instance } = await mountPane(same.layout)

    expect(count(target)).toBe('No differences')
    const disabled = [...target.querySelectorAll<HTMLButtonElement>('.compare-toolbar button')].filter(
      (b) => b.disabled,
    )
    expect(disabled).toHaveLength(2)
    await unmount(instance)
  })

  it('draws each side’s own rows with no fillers, and a ribbon for a change on screen', async () => {
    const { target, instance } = await mountPane()

    const [left, right] = target.querySelectorAll('[data-compare-scroller]')
    expect(left.querySelector('.cell[data-kind="inserted"]')).toBeNull()
    expect(right.querySelectorAll('.cell[data-kind="inserted"]')).toHaveLength(2)
    expect(target.querySelector('.filler')).toBeNull()
    // The left side marks where the inserted block would be with a line, not with rows.
    expect(left.querySelector('.insertion[data-kind="inserted"]')).not.toBeNull()
    await vi.waitFor(() => {
      expect(target.querySelector('[data-compare-connector] path.fill[data-kind="inserted"]')).not.toBeNull()
    })
    await unmount(instance)
  })

  it('renders only the rows near the viewport of a long file', async () => {
    const { target, instance } = await mountPane()

    const drawn = target.querySelectorAll('[data-compare-scroller]')[0].querySelectorAll('.compare-row').length
    expect(drawn).toBeGreaterThan(5)
    expect(drawn).toBeLessThan(40)
    await unmount(instance)
  })
})

describe('CompareTextPane: view options', () => {
  it('re-lays out through compareSetView when an option flips, then refetches', async () => {
    mocks.setView.mockResolvedValue({ ...diff.layout, changes: 1 })
    const { target, instance } = await mountPane()
    const fetchesBefore = mocks.getLines.mock.calls.length

    await pick(target, 'Ignore whitespace')

    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenCalledWith('session_1', { ...DEFAULT_COMPARE_VIEW, ignoreWhitespace: true })
      expect(count(target)).toBe('1 difference')
      expect(mocks.getLines.mock.calls.length).toBeGreaterThan(fetchesBefore)
    })
    await unmount(instance)
  })

  it('sends the other two options by their own field', async () => {
    mocks.setView.mockResolvedValue(diff.layout)
    const { target, instance } = await mountPane()

    await pick(target, 'Ignore line endings')
    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenLastCalledWith('session_1', { ...DEFAULT_COMPARE_VIEW, ignoreLineEndings: true })
    })
    await pick(target, 'Show all lines')
    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenLastCalledWith('session_1', {
        ...DEFAULT_COMPARE_VIEW,
        ignoreLineEndings: true,
        showAll: true,
      })
    })
    await unmount(instance)
  })

  it('expands a fold by id, and an ignore option forgets the expansions while "Show all lines" keeps them', async () => {
    mocks.setView.mockResolvedValue(diff.layout)
    const { target, instance } = await mountPane()
    const left = target.querySelectorAll('[data-compare-scroller]')[0] as HTMLElement
    left.scrollTop = 58 * 18
    left.dispatchEvent(new Event('scroll'))
    await vi.waitFor(() => {
      expect(target.querySelector('button.fold-label')?.textContent).toBe('40 unchanged lines')
    })

    target.querySelector<HTMLButtonElement>('button.fold-label')?.click()
    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenLastCalledWith('session_1', { ...DEFAULT_COMPARE_VIEW, expandedFolds: [60] })
    })
    await pick(target, 'Show all lines')
    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenLastCalledWith('session_1', {
        ...DEFAULT_COMPARE_VIEW,
        showAll: true,
        expandedFolds: [60],
      })
    })
    await pick(target, 'Ignore whitespace')
    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenLastCalledWith('session_1', {
        ...DEFAULT_COMPARE_VIEW,
        showAll: true,
        ignoreWhitespace: true,
      })
    })
    await unmount(instance)
  })

  it('gives focus back to the view after a fold expands, so the change keys still work', async () => {
    mocks.setView.mockResolvedValue(diff.layout)
    const { target, instance } = await mountPane()
    await scrollToFold(target)
    const button = target.querySelector<HTMLButtonElement>('button.fold-label')
    button?.focus()
    expect(document.activeElement).toBe(button)

    button?.click()

    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenCalledTimes(1)
      expect(document.activeElement).toBe(target.querySelector('.compare-scroller'))
    })
    await unmount(instance)
  })

  it('ignores a fold click while an ignore option re-diffs, since its id names the old diff', async () => {
    let releaseFirst: (value: CompareLayout) => void = () => undefined
    mocks.setView.mockImplementationOnce(
      () =>
        new Promise<CompareLayout>((resolve) => {
          releaseFirst = resolve
        }),
    )
    const { target, instance } = await mountPane()
    await scrollToFold(target)

    await pick(target, 'Ignore whitespace')
    target.querySelector<HTMLButtonElement>('button.fold-label')?.click()
    await tick()

    expect(mocks.setView).toHaveBeenCalledTimes(1)
    releaseFirst(diff.layout)
    await unmount(instance)
  })

  it('still expands a fold while a "Show all lines" change is in flight, since the diff stays', async () => {
    mocks.setView.mockImplementationOnce(() => new Promise<CompareLayout>(() => undefined))
    mocks.setView.mockResolvedValue(diff.layout)
    const { target, instance } = await mountPane()
    await scrollToFold(target)

    await pick(target, 'Show all lines')
    target.querySelector<HTMLButtonElement>('button.fold-label')?.click()

    await vi.waitFor(() => {
      expect(mocks.setView).toHaveBeenLastCalledWith('session_1', {
        ...DEFAULT_COMPARE_VIEW,
        showAll: true,
        expandedFolds: [60],
      })
    })
    await unmount(instance)
  })

  it('drops the answer of an option change that a newer one has overtaken', async () => {
    let releaseFirst: (value: CompareLayout) => void = () => undefined
    mocks.setView
      .mockImplementationOnce(
        () =>
          new Promise<CompareLayout>((resolve) => {
            releaseFirst = resolve
          }),
      )
      .mockResolvedValueOnce({ ...diff.layout, changes: 2 })
    const { target, instance } = await mountPane()

    await pick(target, 'Ignore whitespace')
    await pick(target, 'Show all lines')
    await vi.waitFor(() => {
      expect(count(target)).toBe('2 differences')
    })
    releaseFirst({ ...diff.layout, changes: 7 })
    await tick()

    expect(count(target)).toBe('2 differences')
    await unmount(instance)
  })

  it('keeps the options on the shown layout when the newest change fails', async () => {
    let rejectFirst: (error: unknown) => void = () => undefined
    mocks.setView
      .mockImplementationOnce(
        () =>
          new Promise<CompareLayout>((_resolve, reject) => {
            rejectFirst = reject
          }),
      )
      .mockRejectedValueOnce({ kind: 'timedOut' })
    const { target, instance } = await mountPane()

    await pick(target, 'Ignore whitespace')
    await pick(target, 'Show all lines')
    rejectFirst({ kind: 'cancelled' })

    // Neither change was ever laid out, so neither option may claim it was.
    await vi.waitFor(async () => {
      expect(await checked('Show all lines', target)).toBe(false)
      expect(await checked('Ignore whitespace', target)).toBe(false)
    })
    expect(count(target)).toBe('3 differences')
    await unmount(instance)
  })
})

describe('CompareTextPane: reading position across a re-layout', () => {
  it('keeps the line at the top, not the row index, when a re-layout renumbers the rows', async () => {
    // The same diff with the fold open: left line 140 moves from row 100 to row 139.
    const unfolded = fakeDiff([
      { kind: 'equal', left: 3, right: 3 },
      { kind: 'inserted', left: 0, right: 2 },
      { kind: 'equal', left: 27, right: 27 },
      { kind: 'modified', left: 2, right: 1 },
      { kind: 'equal', left: 28, right: 28 },
      { kind: 'equal', left: 40, right: 40 },
      { kind: 'equal', left: 59, right: 59 },
      { kind: 'deleted', left: 3, right: 0 },
      { kind: 'equal', left: 200, right: 200 },
    ])
    mocks.setView.mockImplementation(() => {
      mocks.getLines.mockImplementation((_s: string, side: CompareSide, from: number, n: number) =>
        answerLines(unfolded, side, from, n),
      )
      mocks.getSegments.mockImplementation((_s: string, axis: CompareAxis, from: number, to: number) =>
        answerSegments(unfolded, axis, from, to),
      )
      return Promise.resolve(unfolded.layout)
    })
    const { target, instance } = await mountPane()
    const left = target.querySelectorAll('[data-compare-scroller]')[0] as HTMLElement
    left.scrollTop = 100 * 18
    left.dispatchEvent(new Event('scroll'))
    await vi.waitFor(() => {
      expect(left.querySelector('.compare-row[data-row="100"] .text')?.textContent).toBe('left 140')
    })

    await pick(target, 'Ignore whitespace')

    await vi.waitFor(() => {
      expect(left.scrollTop).toBe(139 * 18)
      expect(left.querySelector('.compare-row[data-row="139"] .text')?.textContent).toBe('left 140')
    })
    await unmount(instance)
  })
})

describe('CompareTextPane: change navigation', () => {
  it('walks to the next change on the key, announces it, and shows which one it is', async () => {
    const { target, instance } = await mountPane()

    pressNext(target)

    await vi.waitFor(() => {
      expect(announced(target)).toBe('Change 1 of 3, lines 4–5')
    })
    expect(mocks.findChange).toHaveBeenCalledWith('session_1', 'left', 0, true)
    expect(position(target)).toBe('Change 1 of 3')
    await unmount(instance)
  })

  it('names the left side’s lines for a block that has rows there', async () => {
    const { target, instance } = await mountPane()

    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 1 of 3')
    })
    pressNext(target)

    await vi.waitFor(() => {
      expect(announced(target)).toBe('Change 2 of 3, lines 31–32')
    })
    expect(mocks.findChange).toHaveBeenLastCalledWith('session_1', 'left', 3, true)
    await unmount(instance)
  })

  it('takes rapid presses one at a time, so the count never drifts', async () => {
    let releaseFirst: (target: CompareChangeTarget | null) => void = () => undefined
    mocks.findChange.mockImplementationOnce(
      () =>
        new Promise<CompareChangeTarget | null>((resolve) => {
          releaseFirst = resolve
        }),
    )
    const { target, instance } = await mountPane()

    pressNext(target)
    pressNext(target)
    pressNext(target)
    await vi.waitFor(() => {
      expect(mocks.findChange).toHaveBeenCalledTimes(1)
    })
    releaseFirst({ change: 1, leftRow: 3, rightRow: 3, alignedRow: 3 })

    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 2 of 3')
    })
    // The presses made meanwhile collapse into one queued step, taken from where the first landed.
    expect(mocks.findChange).toHaveBeenCalledTimes(2)
    expect(mocks.findChange).toHaveBeenLastCalledWith('session_1', 'left', 3, true)
    await unmount(instance)
  })

  it('forgets which change it is on after a hand scroll, and asks from the top row', async () => {
    const { target, instance } = await mountPane()
    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 1 of 3')
    })

    const left = target.querySelectorAll('[data-compare-scroller]')[0] as HTMLElement
    left.scrollTop = 40 * 18
    left.dispatchEvent(new Event('scroll'))
    await vi.waitFor(() => {
      expect(position(target)).toBeUndefined()
    })
    pressNext(target)

    await vi.waitFor(() => {
      expect(mocks.findChange).toHaveBeenLastCalledWith('session_1', 'left', 39, true)
    })
    await unmount(instance)
  })

  it('hears the change keys when focus has fallen to the body', async () => {
    const { target, instance } = await mountPane()
    ;(document.activeElement as HTMLElement | null)?.blur()
    expect(document.activeElement).toBe(document.body)

    document.body.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowDown', altKey: true, bubbles: true, cancelable: true }),
    )

    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 1 of 3')
    })
    await unmount(instance)
  })

  it('walks with the toolbar buttons too, and says when there is no further change', async () => {
    mocks.findChange.mockResolvedValueOnce(null)
    const { target, instance } = await mountPane()

    target.querySelector<HTMLButtonElement>('button[aria-label="Next change"]')?.click()

    await vi.waitFor(() => {
      expect(announced(target)).toBe('No more changes')
    })
    await unmount(instance)
  })
})

/** The rows of `side` (connected) marked as the current change, by row index. */
function currentRows(target: HTMLElement, scroller: number): number[] {
  const side = target.querySelectorAll('[data-compare-scroller]')[scroller]
  return [...side.querySelectorAll('.compare-row')]
    .filter((row) => row.querySelector('.cell[aria-current="true"]') !== null)
    .map((row) => Number(row.getAttribute('data-row')))
}

async function jumpTo(target: HTMLElement, change: number): Promise<void> {
  for (let i = 1; i <= change; i++) {
    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe(`Change ${String(i)} of 3`)
    })
  }
}

describe('CompareTextPane: the current change', () => {
  it('marks the block a jump lands on, on both sides, with its ribbon and scrollbar marker', async () => {
    const { target, instance } = await mountPane()
    await jumpTo(target, 2)

    // Change 2 modifies left rows 30–31 against right row 32.
    await vi.waitFor(() => {
      expect(currentRows(target, 0)).toEqual([30, 31])
      expect(currentRows(target, 1)).toEqual([32])
    })
    const firstRow = target.querySelector('.compare-row[data-row="30"] .cell')
    expect(firstRow?.hasAttribute('data-current-first')).toBe(true)
    expect(target.querySelectorAll('[data-compare-connector] path.edges[data-current]')).toHaveLength(1)
    expect(target.querySelectorAll('.tick-current')).toHaveLength(2)
    await unmount(instance)
  })

  it('marks an insertion point with a tick on the side the block is empty on', async () => {
    const { target, instance } = await mountPane()
    await jumpTo(target, 1)

    await vi.waitFor(() => {
      const left = target.querySelectorAll('[data-compare-scroller]')[0]
      expect(left.querySelector('.insertion[data-current]')).not.toBeNull()
      expect(currentRows(target, 1)).toEqual([3, 4])
    })
    await unmount(instance)
  })

  it('stays while the block is partly on screen, and clears once it’s scrolled away', async () => {
    const { target, instance } = await mountPane()
    await jumpTo(target, 2)
    const left = target.querySelectorAll('[data-compare-scroller]')[0] as HTMLElement

    // The jump put the block a quarter down (top row 26); scrolling to 31 still shows its last row.
    left.scrollTop = 31 * 18
    left.dispatchEvent(new Event('scroll'))
    await tick()
    expect(position(target)).toBe('Change 2 of 3')
    expect(currentRows(target, 0)).toContain(31)

    left.scrollTop = 33 * 18
    left.dispatchEvent(new Event('scroll'))
    await vi.waitFor(() => {
      expect(position(target)).toBeUndefined()
      expect(target.querySelector('.cell[aria-current="true"]')).toBeNull()
    })
    // With no current change the next jump starts from the top row again.
    pressNext(target)
    await vi.waitFor(() => {
      expect(mocks.findChange).toHaveBeenLastCalledWith('session_1', 'left', 32, true)
    })
    await unmount(instance)
  })

  it('clears on a re-layout', async () => {
    mocks.setView.mockResolvedValue(diff.layout)
    const { target, instance } = await mountPane()
    await jumpTo(target, 2)

    await pick(target, 'Show all lines')

    await vi.waitFor(() => {
      expect(position(target)).toBeUndefined()
      expect(target.querySelector('.cell[aria-current="true"]')).toBeNull()
    })
    await unmount(instance)
  })

  it('becomes the change a scrollbar tick stands for when the tick is pressed', async () => {
    // A ruler with one bucket per left row, so the tick at row 120 is change 3's.
    const rulerLeft = Array.from({ length: diff.layout.leftRows }, (_, row) =>
      row === 3
        ? ('inserted' as const)
        : row === 30 || row === 31
          ? ('modified' as const)
          : row >= 120 && row < 123
            ? ('deleted' as const)
            : null,
    )
    const layout = { ...diff.layout, rulerLeft }
    const { target, instance } = await mountPane(layout)
    const track = target.querySelector<HTMLElement>('[data-compare-scrollbar]')
    if (!track) throw new Error('no scrollbar')
    track.getBoundingClientRect = () => ({
      top: 0,
      height: 1000,
      bottom: 1000,
      left: 0,
      right: 10,
      width: 10,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    })
    track.setPointerCapture = () => undefined
    track.hasPointerCapture = () => false

    const y = (120.5 / layout.leftRows) * 1000
    track.dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientY: y, bubbles: true, cancelable: true }))

    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 3 of 3')
      expect(currentRows(target, 0)).toEqual([120, 121, 122])
    })
    await unmount(instance)
  })
})

describe('CompareTextPane: the current change, aligned', () => {
  it('marks the block’s aligned rows on both sides, fillers included', async () => {
    mocks.setting.aligned = true
    const { target, instance } = await mountPane()
    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 1 of 3')
    })
    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 2 of 3')
    })

    // Change 2 is aligned rows 32–33: left rows 30–31, right row 32 and a filler.
    await vi.waitFor(() => {
      const marked = [...target.querySelectorAll('.compare-row')]
        .filter((row) => row.querySelectorAll('.cell[aria-current="true"]').length === 2)
        .map((row) => Number(row.getAttribute('data-row')))
      expect(marked).toEqual([32, 33])
    })
    expect(target.querySelector('.compare-row[data-row="33"] .cell.filler[aria-current="true"]')).not.toBeNull()
    await unmount(instance)
  })
})

describe('CompareTextPane: a modified block Rust cut into pair and gap segments', () => {
  /** Left line 4 rewritten as right lines 4–7 (its partner the last): a gap, then a pair, both change 1. */
  const split = fakeDiff([
    { kind: 'equal', left: 3, right: 3 },
    { kind: 'modified', left: 0, right: 3 },
    { kind: 'modified', left: 1, right: 1, continues: true },
    { kind: 'equal', left: 30, right: 30 },
    { kind: 'inserted', left: 0, right: 2 },
    { kind: 'equal', left: 30, right: 30 },
  ])

  beforeEach(() => {
    mocks.getLines.mockImplementation((_s: string, side: CompareSide, from: number, n: number) =>
      answerLines(split, side, from, n),
    )
    mocks.getSegments.mockImplementation((_s: string, axis: CompareAxis, from: number, to: number) =>
      answerSegments(split, axis, from, to),
    )
    mocks.findChange.mockImplementation((_s: string, axis: CompareAxis, from: number, forward: boolean) =>
      answerFindChange(split, axis, from, forward),
    )
  })

  it('counts and walks the block once, and draws it as one ribbon with no insertion line inside', async () => {
    const { target, instance } = await mountPane(split.layout)

    expect(count(target)).toBe('2 differences')
    await vi.waitFor(() => {
      expect(target.querySelectorAll('[data-compare-connector] path.fill[data-kind="modified"]')).toHaveLength(1)
    })
    const left = target.querySelectorAll('[data-compare-scroller]')[0]
    expect(left.querySelector('.insertion[data-kind="modified"]')).toBeNull()

    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 1 of 2')
    })
    pressNext(target)
    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 2 of 2')
    })
    await unmount(instance)
  })

  it('puts the aligned layout’s fillers above the paired line', async () => {
    mocks.setting.aligned = true
    const { target, instance } = await mountPane(split.layout)

    await vi.waitFor(() => {
      const rows = [3, 4, 5, 6].map((row) => target.querySelector(`.compare-row[data-row="${String(row)}"]`))
      expect(rows.map((row) => row?.querySelector('.cell[data-side="left"]')?.classList.contains('filler'))).toEqual([
        true,
        true,
        true,
        false,
      ])
      expect(rows[3]?.querySelector('.cell[data-side="left"] .text')?.textContent).toContain('left 4')
    })
    await unmount(instance)
  })
})

describe('CompareTextPane: aligned layout', () => {
  it('opens aligned when the setting says so, padding the side that lacks a block', async () => {
    mocks.setting.aligned = true
    const { target, instance } = await mountPane()

    expect(target.querySelectorAll('[data-compare-scroller]')).toHaveLength(1)
    await vi.waitFor(() => {
      expect(target.querySelectorAll('.filler[data-kind="inserted"]')).toHaveLength(2)
    })
    expect(target.querySelector('[data-compare-connector]')).toBeNull()
    await unmount(instance)
  })

  it('switches layout from the menu, keeps the reading position, and remembers the choice', async () => {
    const { target, instance } = await mountPane()
    const left = target.querySelectorAll('[data-compare-scroller]')[0] as HTMLElement
    left.scrollTop = 50 * 18
    left.dispatchEvent(new Event('scroll'))
    await tick()

    await pick(target, 'Align changes')

    await vi.waitFor(() => {
      expect(target.querySelectorAll('[data-compare-scroller]')).toHaveLength(1)
      // Left row 50 sits two aligned rows further down (the inserted block's fillers above it).
      expect(target.querySelector('[data-compare-scroller]')?.scrollTop).toBe(52 * 18)
    })
    expect(mocks.setting.aligned).toBe(true)
    await unmount(instance)
  })

  it('navigates on the aligned axis', async () => {
    mocks.setting.aligned = true
    const { target, instance } = await mountPane()

    pressNext(target)

    await vi.waitFor(() => {
      expect(position(target)).toBe('Change 1 of 3')
    })
    expect(mocks.findChange).toHaveBeenCalledWith('session_1', 'aligned', 0, true)
    await unmount(instance)
  })
})
