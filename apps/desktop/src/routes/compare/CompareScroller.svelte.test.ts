/**
 * The scroller's position reports: only the person's own scrolling says `user: true`. A layout
 * that shrinks under the position makes the browser clamp `scrollTop`, and that clamp is the
 * view's doing, not the person's, so it must not take the lead in the connected layout.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createRawSnippet, flushSync, mount, unmount } from 'svelte'
import CompareScroller from './CompareScroller.svelte'
import { COMPARE_HBAR_HEIGHT, compareRowHeight } from './compare-text'
import type { ScrollPosition, SidewaysGesture } from './compare-view-api'

let heightSpy: { mockRestore: () => void }

beforeEach(() => {
  document.body.innerHTML = ''
  heightSpy = vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(318)
})

afterEach(() => {
  heightSpy.mockRestore()
})

const row = createRawSnippet((index: () => number) => ({
  render: () => `<div class="compare-row">${String(index())}</div>`,
}))

/** jsdom lays nothing out: give the scroller a browser's `scrollTop`, clamped to the spacer. */
function clampLikeABrowser(container: HTMLElement): void {
  let stored = 0
  Object.defineProperty(container, 'scrollTop', {
    configurable: true,
    get: () => {
      const spacer = container.querySelector<HTMLElement>('.spacer')
      const max = Math.max(0, parseFloat(spacer?.style.height ?? '0') - container.clientHeight)
      return Math.min(stored, max)
    },
    set: (value: number) => {
      stored = value
    },
  })
}

function mountScroller(extra: { onSideways?: (gesture: SidewaysGesture) => void } = {}) {
  const reports: ScrollPosition[] = []
  const target = document.createElement('div')
  document.body.appendChild(target)
  const instance = mount(CompareScroller, {
    target,
    props: {
      totalRows: 1000,
      ariaLabel: 'Left side',
      row,
      onScroll: (position: ScrollPosition) => reports.push(position),
      onViewport: () => undefined,
      ...extra,
    },
  })
  flushSync()
  const container = target.querySelector<HTMLElement>('[data-compare-scroller]')
  if (!container) throw new Error('no scroller')
  return { instance, container, reports }
}

const wheel = (init: WheelEventInit) => new WheelEvent('wheel', { bubbles: true, cancelable: true, ...init })

describe('CompareScroller: the wheel', () => {
  // WKWebView can latch a wheel onto a clipping box inside the scroller and drop it, so the scroller
  // moves itself for a vertical wheel in every engine.
  it.each([
    ['pixels', 0, 45, 45],
    ['lines', 1, 3, 3 * compareRowHeight()],
    ['pages', 2, 1, 318 - COMPARE_HBAR_HEIGHT],
  ])('scrolls by a wheel’s %s and reports it as the person’s scroll', async (_name, deltaMode, deltaY, moved) => {
    const { instance, container, reports } = mountScroller()
    container.scrollTop = 100

    const event = wheel({ deltaY, deltaMode })
    container.dispatchEvent(event)

    expect(event.defaultPrevented).toBe(true)
    expect(container.scrollTop).toBe(100 + moved)
    // The browser's scroll event for that move: the person's, so the connected layout follows it.
    container.dispatchEvent(new Event('scroll'))
    expect(reports.at(-1)).toEqual({ top: (100 + moved) / compareRowHeight(), user: true })
    await unmount(instance)
  })

  it('hands a sideways wheel to the layout and leaves the position alone', async () => {
    const sideways: SidewaysGesture[] = []
    const { instance, container } = mountScroller({ onSideways: (gesture) => sideways.push(gesture) })

    container.dispatchEvent(wheel({ deltaX: 30, deltaY: 2 }))

    expect(sideways.map((gesture) => gesture.delta)).toEqual([30])
    expect(container.scrollTop).toBe(0)
    await unmount(instance)
  })
})

describe('CompareScroller', () => {
  it('reports a clamp from a shorter layout as not the person’s scroll', async () => {
    const props = $state({ totalRows: 1000 })
    const reports: ScrollPosition[] = []
    const target = document.createElement('div')
    document.body.appendChild(target)
    const instance = mount(CompareScroller, {
      target,
      props: {
        get totalRows() {
          return props.totalRows
        },
        ariaLabel: 'Left side',
        row,
        onScroll: (position: ScrollPosition) => reports.push(position),
        onViewport: () => undefined,
      },
    })
    flushSync()
    const container = target.querySelector<HTMLElement>('[data-compare-scroller]')
    if (!container) throw new Error('no scroller')
    clampLikeABrowser(container)

    container.scrollTop = 900 * 18
    container.dispatchEvent(new Event('scroll'))
    expect(reports.at(-1)).toEqual({ top: 900, user: true })

    props.totalRows = 100
    flushSync()
    // The browser's own scroll event for the clamp arrives after the re-layout.
    container.dispatchEvent(new Event('scroll'))

    const afterShrink = reports.slice(reports.findIndex((r) => r.top === 900) + 1)
    expect(afterShrink.length).toBeGreaterThan(0)
    expect(afterShrink.every((r) => !r.user)).toBe(true)
    expect(afterShrink.at(-1)?.top).toBe(container.scrollTop / 18)
    await unmount(instance)
  })
})
