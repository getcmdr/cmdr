/**
 * Full view's manual column widths, mounted (#804): auto renders today's grid with a
 * draggable border per column, a drag turns the tab manual from the rendered widths,
 * manual tracks never drop in a narrow pane (the rows scroll sideways and the header
 * follows), "Auto set column widths" switches both ways, and a list whose widths
 * aren't the user's (no `onColumnWidthsStateChange`) has no handles at all.
 *
 * Widths come from the 7 px-per-character fake measurer: Ext 28, Size 40, date 107.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { flushSync, tick } from 'svelte'
import { fileEntry, mountFullList } from './test-full-list'
import { _setMeasureForTests } from './measure-column-widths'
import type { ColumnWidthsState } from './full-list-column-widths'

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
    expect(rowTemplate(list.target)).toMatch(/^16px minmax\(\d+px, 1fr\) \d+px 100px \d+px$/)
  })

  it('manual never drops a column in a narrow pane; the rows get a min width to scroll by', async () => {
    const manual: ColumnWidthsState = { mode: 'manual', widths: { name: 300, ext: 40, size: 70, date: 120 } }
    const { list } = await mountWith(250, manual)
    expect(list.target.querySelectorAll('.col-date').length).toBe(1)
    expect(list.target.querySelectorAll('.col-ext').length).toBe(1)
    expect(rowTemplate(list.target)).toBe('16px minmax(300px, 1fr) 40px 70px 120px')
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

  it('"Auto set column widths" goes back to auto, and leaves it from what’s on screen', async () => {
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
