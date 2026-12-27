/**
 * Dragging a Full-view column border (#804): a press under the threshold changes
 * nothing, a drag writes one frame at a time and commits once on release, a drag
 * from auto starts from the rendered layout, Escape and pointercancel put the
 * column back, and a double-click fits the column to its content.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { createColumnResize, type ColumnResizeDeps } from './full-list-column-resize.svelte'
import { layoutColumns, MAX_COLUMN_WIDTH, type ManualColumnWidths } from './full-list-column-widths'

const auto = { ext: 40, size: 70, date: 95, git: 28, tags: 60, attributes: 80 }
const present = new Set(['ext', 'size', 'date'] as const)
const minWidths = { name: 42, git: 20, ext: 35, tags: 40, size: 42, date: 90, attributes: 60 }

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

describe('nudge, the keyboard’s way', () => {
  it('from auto: seeds from what’s rendered and commits the new width, as a drag does', () => {
    const { resize, commit } = setup()
    expect(resize.nudge('size', 10)).toBe(80)
    expect(commit).toHaveBeenCalledExactlyOnceWith({ name: 223, ext: 40, size: 80, date: 95 })
  })

  it('from manual: moves that column alone', () => {
    const manual = { name: 100, ext: 40, size: 70, date: 95 }
    const { resize, commit } = setup(manual)
    expect(resize.nudge('name', -10)).toBe(90)
    expect(commit).toHaveBeenCalledExactlyOnceWith({ ...manual, name: 90 })
  })

  it('starts a column with no stored width from the width it renders at', () => {
    const { resize, commit } = setup({ name: 100, ext: 40, date: 95 })
    expect(resize.nudge('size', 10)).toBe(80)
    expect(commit).toHaveBeenCalledExactlyOnceWith({ name: 100, ext: 40, size: 80, date: 95 })
  })

  it('stops at the floor and at the ceiling, and commits nothing once there', () => {
    const nearFloor = setup({ name: 200, ext: 40, size: minWidths.size + 4, date: 95 })
    expect(nearFloor.resize.nudge('size', -10)).toBe(minWidths.size)
    const atFloor = setup({ name: 200, ext: 40, size: minWidths.size, date: 95 })
    expect(atFloor.resize.nudge('size', -10)).toBeNull()
    expect(atFloor.commit).not.toHaveBeenCalled()
    const atCeiling = setup({ name: MAX_COLUMN_WIDTH, ext: 40, size: 70, date: 95 })
    expect(atCeiling.resize.nudge('name', 10)).toBeNull()
    expect(atCeiling.commit).not.toHaveBeenCalled()
  })

  it('never widens a column it was asked to narrow, though auto draws it under its floor', () => {
    // Auto fits a track to its rows, which can be narrower than its header's floor.
    const { resize, commit } = setup(undefined, { minWidths: () => ({ ...minWidths, size: 75 }) })
    expect(resize.nudge('size', -10)).toBeNull()
    expect(commit).not.toHaveBeenCalled()
  })

  it('leaves a column alone while the mouse drags one', () => {
    const { resize, commit, handle } = setup()
    press(resize, handle, 'size', 100)
    expect(resize.nudge('size', 10)).toBeNull()
    expect(commit).not.toHaveBeenCalled()
    release()
  })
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

  it('a manual Name drag moves the border with the pointer, even with spare room on the right', () => {
    const manual = { name: 100, ext: 40, size: 70, date: 95 }
    const { resize, commit, handle } = setup(manual)
    press(resize, handle, 'name', 300)
    move(320)
    release()
    // Name renders at its stored 100 (spare room sits after the date), so + 20 is 120.
    expect(commit).toHaveBeenCalledWith({ ...manual, name: 120 })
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
