import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { OWN_PRESS_MS, isStillOwnPress, lastOwnPress, startOwnPressWatch } from './own-press'

let stop: () => void

beforeEach(() => {
  vi.useFakeTimers()
  stop = startOwnPressWatch()
})

afterEach(() => {
  stop()
  vi.useRealTimers()
  document.body.innerHTML = ''
})

function key(init: KeyboardEventInit, target: EventTarget = document.body): void {
  target.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, ...init }))
}

describe('the person’s own press', () => {
  it('holds for a moment after an Enter, and then no longer', () => {
    key({ key: 'Enter' })
    const press = lastOwnPress()
    vi.advanceTimersByTime(OWN_PRESS_MS)
    expect(isStillOwnPress(press)).toBe(true)
    vi.advanceTimersByTime(1)
    expect(isStillOwnPress(press)).toBe(false)
  })

  it('holds after a click, and is heard even where a dialog stops the event', () => {
    const dialog = document.createElement('div')
    document.body.appendChild(dialog)
    dialog.addEventListener('pointerdown', (event) => {
      event.stopPropagation()
    })
    dialog.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    expect(isStillOwnPress(lastOwnPress())).toBe(true)
  })

  it.each([
    [
      'a key',
      () => {
        key({ key: 'ArrowDown' })
      },
    ],
    ['a click', () => document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))],
  ])('is over at %s since', (_what, act) => {
    key({ key: 'Enter' })
    const press = lastOwnPress()
    act()
    expect(isStillOwnPress(press)).toBe(false)
  })

  it('counts a held Enter as one press', () => {
    key({ key: 'Enter' })
    const press = lastOwnPress()
    key({ key: 'Enter', repeat: true })
    expect(isStillOwnPress(press)).toBe(true)
  })

  it('takes no typed letter for a press, but does take ⌘V, and Space on a button', () => {
    key({ key: 'Enter' })
    key({ key: 'a' })
    expect(lastOwnPress()).toBeNull()

    key({ key: 'v', metaKey: true })
    expect(lastOwnPress()).not.toBeNull()

    key({ key: ' ' })
    expect(lastOwnPress()).toBeNull()
    const button = document.createElement('button')
    document.body.appendChild(button)
    key({ key: ' ' }, button)
    expect(lastOwnPress()).not.toBeNull()
  })

  it('knows of none once stopped', () => {
    key({ key: 'Enter' })
    stop()
    expect(lastOwnPress()).toBeNull()
  })
})
