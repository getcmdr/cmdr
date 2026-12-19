/**
 * Dragging a Full-view column border (#804): a press under the threshold changes
 * nothing, a drag writes one frame at a time and commits once on release, a drag
 * from auto starts from the rendered layout, Escape and pointercancel put the
 * column back, and a double-click fits the column to its content.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { createColumnResize, type ColumnResizeDeps } from './full-list-column-resize.svelte'
import { layoutColumns, type ManualColumnWidths } from './full-list-column-widths'

const auto = { ext: 40, size: 70, date: 95, git: 28 }
const present = { git: false, ext: true, size: true, date: true }
const minWidths = { name: 42, git: 20, ext: 35, size: 42, date: 90 }

let frames: (() => void)[] = []
const flushFrames = (): void => {
  const pending = frames
  frames = []
  for (const cb of pending) cb()
}

function setup(manual?: ManualColumnWidths, overrides: Partial<ColumnResizeDeps> = {}) {
  const commit = vi.fn<(widths: ManualColumnWidths) => void>()
  const layout = layoutColumns({ rowAreaWidth: 500, iconWidth: 16, present, auto, manual })
  const resize = createColumnResize({
    layout: () => layout,
    manual: () => manual,
    auto: () => auto,
    minWidths: () => minWidths,
    fitWidth: (column) => (column === 'name' ? 180 : auto[column]),
    commit,
    requestFrame: (cb) => frames.push(cb),
    cancelFrame: () => {},
    ...overrides,
  })
  const handle = document.createElement('div')
  document.body.append(handle)
  return { resize, commit, handle }
}

function press(resize: ReturnType<typeof setup>['resize'], handle: HTMLElement, column: 'name' | 'size', x: number) {
  handle.addEventListener(
    'pointerdown',
    (e) => {
      resize.start(column, e)
    },
    { once: true },
  )
  handle.dispatchEvent(
    new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0, clientX: x, pointerId: 1 }),
  )
}
const move = (x: number) => window.dispatchEvent(new PointerEvent('pointermove', { clientX: x, pointerId: 1 }))
const release = () => window.dispatchEvent(new PointerEvent('pointerup', { pointerId: 1 }))

beforeEach(() => {
  frames = []
})

describe('createColumnResize', () => {
  it('a click without travel never resizes', () => {
    const { resize, commit, handle } = setup()
    press(resize, handle, 'size', 100)
    move(102)
    release()
    flushFrames()
    expect(commit).not.toHaveBeenCalled()
    expect(resize.dragging).toBeNull()
  })

  it('from auto: seeds from what’s rendered, previews per frame, commits once on release', () => {
    const { resize, commit, handle } = setup()
    press(resize, handle, 'size', 100)
    expect(resize.dragging).toBe('size')
    move(110)
    move(130)
    expect(resize.override).toBeNull() // nothing until the frame
    flushFrames()
    // Name is seeded at its rendered 223, Size grows by 30.
    expect(resize.override).toEqual({ name: 223, ext: 40, size: 100, date: 95 })
    release()
    expect(commit).toHaveBeenCalledTimes(1)
    expect(commit).toHaveBeenCalledWith({ name: 223, ext: 40, size: 100, date: 95 })
    expect(resize.override).toBeNull()
    expect(resize.dragging).toBeNull()
  })

  it('starts a Name drag from its RENDERED width, which can exceed the stored one', () => {
    const manual = { name: 100, ext: 40, size: 70, date: 95 }
    const { resize, commit, handle } = setup(manual)
    press(resize, handle, 'name', 300)
    move(320)
    release()
    // rendered Name = 223 (it absorbs the spare room), + 20
    expect(commit).toHaveBeenCalledWith({ ...manual, name: 243 })
  })

  it('holds the column at its floor', () => {
    const { resize, commit, handle } = setup({ name: 200, ext: 40, size: 70, date: 95 })
    press(resize, handle, 'size', 300)
    move(0)
    release()
    expect(commit).toHaveBeenCalledWith({ name: 200, ext: 40, size: minWidths.size, date: 95 })
  })

  it('Escape puts the column back', () => {
    const { resize, commit, handle } = setup()
    press(resize, handle, 'size', 100)
    move(150)
    flushFrames()
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    release()
    expect(commit).not.toHaveBeenCalled()
    expect(resize.override).toBeNull()
  })

  it('a cancelled pointer puts the column back', () => {
    const { resize, commit, handle } = setup()
    press(resize, handle, 'size', 100)
    move(150)
    window.dispatchEvent(new PointerEvent('pointercancel', { pointerId: 1 }))
    expect(commit).not.toHaveBeenCalled()
  })

  it('ignores a non-primary button', () => {
    const { resize, handle } = setup()
    handle.addEventListener(
      'pointerdown',
      (e) => {
        resize.start('size', e)
      },
      { once: true },
    )
    handle.dispatchEvent(new PointerEvent('pointerdown', { button: 2, clientX: 0 }))
    expect(resize.dragging).toBeNull()
  })

  it('a double-click fits the column to its content and stays manual', () => {
    const manual = { name: 400, ext: 90, size: 70, date: 95 }
    const { resize, commit } = setup(manual)
    resize.fit('ext')
    expect(commit).toHaveBeenLastCalledWith({ ...manual, ext: 40 })
    resize.fit('name')
    expect(commit).toHaveBeenLastCalledWith({ ...manual, name: 180 })
  })

  it('a fit never goes under the column’s floor, and skips with nothing measured', () => {
    const { resize, commit } = setup(undefined, { fitWidth: () => 0 })
    resize.fit('name')
    expect(commit).not.toHaveBeenCalled()
  })
})
