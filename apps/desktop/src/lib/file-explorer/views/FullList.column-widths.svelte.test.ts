/**
 * Full view's manual column widths, mounted (#804): auto renders today's grid with a
 * draggable border per column, a drag turns the tab manual from the rendered widths,
 * manual tracks never drop in a narrow pane (the rows scroll sideways and the header
 * follows), "Automatic column widths" switches both ways, and a list whose widths
 * aren't the user's (no `onColumnWidthsStateChange`) has no handles at all.
 *
 * Widths come from the 7 px-per-character fake measurer: Ext 28, Size 40, date 107.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync, tick } from 'svelte'
import { fileEntry, mountFullList } from './test-full-list'
import { _setMeasureForTests } from './measure-column-widths'
import type { ColumnWidthsState } from './full-list-column-widths'
import { withPlatform } from '#lib/platform/test-platform.js'
import { DEFAULT_VISIBLE, type ToggleableColumn, type VisibleColumns } from './full-list-column-model'

vi.mock('#lib/tauri-commands/index.js', async () => (await import('./test-file-list-mocks')).tauriCommandsMock())
vi.mock('#lib/icon-cache.js', async () => (await import('./test-file-list-mocks')).iconCacheMock())
vi.mock('#lib/indexing/index-state.svelte.js', async () => (await import('./test-file-list-mocks')).indexStateMock())
vi.mock('#lib/settings/settings-store.js', async () => (await import('./test-file-list-mocks')).settingsStoreMock())
vi.mock('#lib/settings/reactive-settings.svelte.js', async () =>
  (await import('./test-file-list-mocks')).reactiveSettingsMock(),
)

beforeEach(() => {
  _setMeasureForTests((text) => text.length * 7)
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
    cb(0)
    return 0
  })
})
afterEach(() => {
  _setMeasureForTests(null)
  vi.unstubAllGlobals()
})

const entries = [fileEntry({ name: 'report.md', iconId: 'ext:md', size: 2048 })]

async function mountWith(
  clientWidth: number,
  initial: ColumnWidthsState = { mode: 'auto' },
  resizable = true,
  onSortChange?: () => void,
) {
  const live = $state<{ columnWidthsState: ColumnWidthsState }>({ columnWidthsState: initial })
  const onChange = vi.fn((next: ColumnWidthsState) => {
    live.columnWidthsState = next
  })
  const list = await mountFullList({
    entries,
    viewport: { clientHeight: 400, clientWidth, offsetWidth: clientWidth },
    liveProps: live,
    props: { ...(resizable ? { onColumnWidthsStateChange: onChange } : {}), onSortChange },
  })
  return { list, live, onChange }
}

const rowTemplate = (target: HTMLElement) =>
  target.querySelector<HTMLElement>('.file-entry')?.style.gridTemplateColumns ?? ''
const handles = (target: HTMLElement) => [...target.querySelectorAll<HTMLElement>('.column-resize-handle')]

function drag(handle: HTMLElement, from: number, to: number) {
  handle.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0, clientX: from }))
  window.dispatchEvent(new PointerEvent('pointermove', { clientX: to }))
  flushSync()
  window.dispatchEvent(new PointerEvent('pointerup', {}))
}

describe('FullList column widths', () => {
  it('renders a separator per column border in auto, the grid unchanged', async () => {
    const { list } = await mountWith(800)
    expect(rowTemplate(list.target)).toMatch(/^16px 1fr \d+px \d+px \d+px$/)
    const hs = handles(list.target)
    expect(hs.map((h) => h.dataset.column)).toEqual(['name', 'ext', 'size', 'date'])
    expect(hs[2].getAttribute('role')).toBe('separator')
    expect(hs[2].getAttribute('aria-orientation')).toBe('vertical')
    expect(hs[2].getAttribute('aria-label')).toBe('Resize the Size column')
    expect(Number(hs[2].getAttribute('aria-valuenow'))).toBeGreaterThan(0)
    expect(Number(hs[2].getAttribute('aria-valuemin'))).toBeGreaterThan(0)
  })

  it('has no handles where the widths aren’t the user’s', async () => {
    const { list } = await mountWith(800, { mode: 'auto' }, false)
    expect(list.rowNames()).toEqual(['report.md'])
    expect(handles(list.target)).toEqual([])
  })

  it('a drag turns the tab manual from the rendered widths and never sorts', async () => {
    const onSortChange = vi.fn()
    const { list, live, onChange } = await mountWith(800, { mode: 'auto' }, true, onSortChange)
    const sizeHandle = handles(list.target).find((h) => h.dataset.column === 'size')
    if (!sizeHandle) throw new Error('no Size handle')
    drag(sizeHandle, 500, 560)
    sizeHandle.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await tick()
    expect(onSortChange).not.toHaveBeenCalled()
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(live.columnWidthsState.mode).toBe('manual')
    if (live.columnWidthsState.mode !== 'manual') return
    expect(live.columnWidthsState.widths.size).toBe(40 + 60)
    // Name was seeded from what rendered, so nothing jumped.
    expect(live.columnWidthsState.widths.name).toBeGreaterThan(400)
    expect(rowTemplate(list.target)).toMatch(/^16px \d+px \d+px 100px \d+px$/)
  })

  it('the divider keys on a header turn the tab manual, one step per press, and stop at the floor', async () => {
    withPlatform('macos')
    const { list, live, onChange } = await mountWith(800)
    const header = list.target.querySelector('button[data-column="size"]')
    const press = (key: string) => {
      header?.dispatchEvent(
        new KeyboardEvent('keydown', { key, ctrlKey: true, altKey: true, bubbles: true, cancelable: true }),
      )
      flushSync()
    }
    const size = () => (live.columnWidthsState.mode === 'manual' ? live.columnWidthsState.widths.size : undefined)
    press('ArrowRight')
    expect(size()).toBe(50)
    press('ArrowRight')
    expect(size()).toBe(60)
    expect(rowTemplate(list.target)).toMatch(/^16px \d+px \d+px 60px \d+px$/)
    for (let i = 0; i < 10; i++) press('ArrowLeft')
    const min = Number(
      handles(list.target)
        .find((h) => h.dataset.column === 'size')
        ?.getAttribute('aria-valuemin'),
    )
    expect(size()).toBe(min)
    const saves = onChange.mock.calls.length
    press('ArrowLeft')
    expect(onChange).toHaveBeenCalledTimes(saves)
  })

  it('a held divider key moves the border at once: no slide until the presses stop', async () => {
    withPlatform('macos')
    const { list } = await mountWith(800)
    vi.useFakeTimers()
    try {
      const header = list.target.querySelector('button[data-column="size"]')
      const still = () =>
        ['.header-row', '.file-entry'].map((s) => list.target.querySelector(s)?.classList.contains('no-transition'))
      expect(still()).toEqual([false, false])
      for (let i = 0; i < 3; i++) {
        header?.dispatchEvent(
          new KeyboardEvent('keydown', {
            key: 'ArrowRight',
            ctrlKey: true,
            altKey: true,
            repeat: i > 0,
            bubbles: true,
          }),
        )
        flushSync()
        expect(still()).toEqual([true, true])
        vi.advanceTimersByTime(100)
      }
      vi.advanceTimersByTime(1000)
      flushSync()
      expect(still()).toEqual([false, false])
      // The resize cursor and the border's highlight belong to a drag alone.
      expect(list.target.querySelector('.header-row.is-resizing')).toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  it('manual never drops a column in a narrow pane; the rows get a min width to scroll by', async () => {
    const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 120 } }
    const { list } = await mountWith(250, manual)
    expect(list.target.querySelectorAll('.col-date').length).toBe(1)
    expect(list.target.querySelectorAll('.col-ext').length).toBe(1)
    expect(rowTemplate(list.target)).toBe('16px 300px 40px 70px 120px')
    const region = list.target.querySelector<HTMLElement>('.listbox-region')
    // 24 chrome + (16 + 8) + (40 + 8) + (70 + 8) + (120 + 8) + 300
    expect(region?.style.minWidth).toBe('602px')
    expect(list.target.querySelector('.full-list')?.classList.contains('has-manual-widths')).toBe(true)
    expect(list.target.querySelector<HTMLElement>('.header-row')?.style.minWidth).toBe('602px')
  })

  it('the header follows the rows’ sideways scroll', async () => {
    const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 120 } }
    const { list } = await mountWith(250, manual)
    const scroller = list.target.querySelector<HTMLElement>('.full-list')
    if (!scroller) throw new Error('no scroller')
    scroller.scrollLeft = 90
    scroller.dispatchEvent(new Event('scroll'))
    await tick()
    expect(list.target.querySelector<HTMLElement>('.header-row')?.style.transform).toBe('translateX(-90px)')
  })

  // Each press pushed the border further past the pane's edge, so you couldn't see what you were doing.
  it('the divider keys scroll along, so the border they move stays in view', async () => {
    withPlatform('macos')
    const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 180, ext: 40, size: 70, date: 120 } }
    const { list } = await mountWith(250, manual)
    const scroller = list.target.querySelector<HTMLElement>('.full-list')
    if (!scroller) throw new Error('no scroller')
    const press = async (column: string, key: string) => {
      list.target
        .querySelector(`button[data-column="${column}"]`)
        ?.dispatchEvent(
          new KeyboardEvent('keydown', { key, ctrlKey: true, altKey: true, bubbles: true, cancelable: true }),
        )
      await tick()
      await tick()
    }
    const border = (column: string) =>
      parseFloat(handles(list.target).find((h) => h.dataset.column === column)?.style.left ?? 'NaN')
    const inView = (column: string) =>
      border(column) >= scroller.scrollLeft && border(column) <= scroller.scrollLeft + 250

    await press('name', 'ArrowRight')
    expect(inView('name')).toBe(true)
    expect(scroller.scrollLeft, 'nothing scrolls while the border is in view').toBe(0)
    for (let i = 0; i < 12; i++) await press('name', 'ArrowRight')
    expect(border('name')).toBeGreaterThan(250)
    expect(inView('name')).toBe(true)
    expect(list.target.querySelector<HTMLElement>('.header-row')?.style.transform).toBe(
      `translateX(${String(-scroller.scrollLeft)}px)`,
    )

    // And back: narrowing walks the border left, out of the other side.
    for (let i = 0; i < 28; i++) await press('name', 'ArrowLeft')
    expect(inView('name')).toBe(true)
  })

  it('"Automatic column widths" goes back to auto, and leaves it from what’s on screen', async () => {
    const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 120 } }
    const { list, live } = await mountWith(800, manual)
    const component = list.component as unknown as { setAutoColumnWidths: (auto: boolean) => void }
    component.setAutoColumnWidths(true)
    await tick()
    expect(live.columnWidthsState).toEqual({ mode: 'auto' })
    expect(rowTemplate(list.target)).toMatch(/^16px 1fr /)
    component.setAutoColumnWidths(false)
    await tick()
    expect(live.columnWidthsState.mode).toBe('manual')
    if (live.columnWidthsState.mode === 'manual') expect(live.columnWidthsState.widths.size).toBe(40)
  })
})

describe('FullList column visibility', () => {
  async function mountVisible(clientWidth: number, initial: ColumnWidthsState = { mode: 'auto' }) {
    const live = $state<{ columnWidthsState: ColumnWidthsState; visibleColumns: VisibleColumns }>({
      columnWidthsState: initial,
      visibleColumns: DEFAULT_VISIBLE,
    })
    const onVisible = vi.fn((next: VisibleColumns) => {
      live.visibleColumns = next
    })
    const list = await mountFullList({
      entries,
      viewport: { clientHeight: 400, clientWidth, offsetWidth: clientWidth },
      liveProps: live,
      props: {
        onColumnWidthsStateChange: (next: ColumnWidthsState) => {
          live.columnWidthsState = next
        },
        onVisibleColumnsChange: onVisible,
      },
    })
    const component = list.component as unknown as {
      setColumnVisible: (column: ToggleableColumn, on: boolean) => void
    }
    return { list, live, onVisible, component }
  }
  const cellColumns = (target: HTMLElement) =>
    [...(target.querySelector('.file-entry')?.children ?? [])].map((el) => el.className.match(/col-(\w+)/)?.[1])

  it('hides and shows each column in the tab, cells, header, and grid together', async () => {
    const { list, live, onVisible, component } = await mountVisible(800)
    expect(cellColumns(list.target).filter(Boolean)).toEqual(['name', 'ext', 'size', 'date'])

    component.setColumnVisible('size', false)
    await tick()
    expect([...live.visibleColumns]).toEqual(['date'])
    expect(cellColumns(list.target).filter(Boolean)).toEqual(['name', 'ext', 'date'])
    expect(rowTemplate(list.target)).toMatch(/^16px 1fr \d+px \d+px$/)
    expect(handles(list.target).map((h) => h.dataset.column)).toEqual(['name', 'ext', 'date'])

    component.setColumnVisible('tags', true)
    component.setColumnVisible('attributes', true)
    await tick()
    expect(cellColumns(list.target).filter(Boolean)).toEqual(['name', 'ext', 'tags', 'date', 'attributes'])
    expect(
      [...list.target.querySelectorAll('.header-row .sortable-header .label')].map((el) => el.textContent),
    ).toContain('Tags')
    // An empty track still sizes to its header label (7 px per character).
    expect(rowTemplate(list.target)).toMatch(/^16px 1fr \d+px \d+px \d+px \d+px$/)

    // A no-op toggle writes nothing.
    const calls = onVisible.mock.calls.length
    component.setColumnVisible('tags', true)
    expect(onVisible).toHaveBeenCalledTimes(calls)
  })

  it('a narrow auto pane drops Attributes before the date; manual drops nothing', async () => {
    const { list, component } = await mountVisible(330)
    component.setColumnVisible('attributes', true)
    await tick()
    expect(cellColumns(list.target)).not.toContain('attributes')

    const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 120 } }
    const narrowManual = await mountVisible(250, manual)
    narrowManual.component.setColumnVisible('attributes', true)
    await tick()
    expect(cellColumns(narrowManual.list.target)).toContain('attributes')
  })

  it('a drag commits Ext, Size, and the date even while they’re hidden, so an older build keeps the layout', async () => {
    const { list, live, component } = await mountVisible(800)
    component.setColumnVisible('size', false)
    component.setColumnVisible('date', false)
    await tick()
    const nameHandle = handles(list.target).find((h) => h.dataset.column === 'name')
    if (!nameHandle) throw new Error('no Name handle')
    drag(nameHandle, 400, 300)
    await tick()
    expect(live.columnWidthsState.mode).toBe('manual')
    if (live.columnWidthsState.mode !== 'manual') return
    expect(Object.keys(live.columnWidthsState.widths).sort()).toEqual(['date', 'ext', 'name', 'size'])
  })
})
