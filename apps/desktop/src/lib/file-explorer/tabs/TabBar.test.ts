import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createRawSnippet, mount, tick, type Snippet } from 'svelte'
import TabBar from './TabBar.svelte'
import { installLayoutMock } from '#lib/test-layout.js'
import { createTabDragController, type TabDragController } from './tab-drag-controller.svelte'
import type { TabState } from './tab-types'

/**
 * A tab too narrow to hold a label AND a close button drops the close button.
 * That used to be a `@container (max-width: 80px)` query, which needs Safari 16;
 * on the Safari 15 that macOS 12 ships, the whole block is dropped silently and
 * every tab keeps a close button that doesn't fit. These tests pin the
 * measured-in-JS replacement at the same threshold.
 */

const noop = () => {}

function makeTab(id: string, path: string, pinned = false): TabState {
  return {
    id,
    path,
    volumeId: 'root',
    history: { stack: [{ volumeId: 'root', path }], currentIndex: 0 },
    sortBy: 'name',
    sortOrder: 'ascending',
    viewMode: 'full',
    columnWidths: { mode: 'auto' },
    pinned,
    cursorFilename: null,
    unreachable: null,
  }
}

function dragControllerFor(tabs: TabState[]): TabDragController {
  return createTabDragController({ getTabs: () => tabs, maxTabs: 10, onDrop: noop })
}

interface MountOptions {
  tabs?: TabState[]
  controller?: TabDragController
  onTabSwitch?: (tabId: string) => void
  onPaneFocus?: () => void
  onNewTab?: () => void
  trailing?: Snippet
  paneId?: 'left' | 'right'
  isPaneFocused?: boolean
}

function mountTabBar(target: HTMLElement, opts: MountOptions = {}) {
  const tabs = opts.tabs ?? [makeTab('t1', '/Users/test/one'), makeTab('t2', '/Users/test/two')]
  const paneId = opts.paneId ?? 'left'
  mount(TabBar, {
    target,
    props: {
      tabs,
      activeTabId: 't1',
      paneId,
      isPaneFocused: opts.isPaneFocused ?? true,
      maxTabs: 10,
      drag: (opts.controller ?? dragControllerFor(tabs)).forPane(paneId),
      onTabSwitch: opts.onTabSwitch ?? noop,
      onTabClose: noop,
      onTabMiddleClick: noop,
      onNewTab: opts.onNewTab ?? noop,
      onContextMenu: noop,
      onPaneFocus: opts.onPaneFocus ?? noop,
      trailing: opts.trailing,
    },
  })
}

/** The tablist's name speaks the side in copy, never the raw `left` / `right` id. */
describe('TabBar tablist name', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
  })

  it.each([
    ['left', 'Left pane tabs'],
    ['right', 'Right pane tabs'],
  ] as const)('names the %s pane’s tablist “%s”', async (paneId, expected) => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mountTabBar(target, { paneId })
    await tick()

    expect(target.querySelector('[role="tablist"]')?.getAttribute('aria-label')).toBe(expected)
  })
})

/**
 * The trailing slot holds the window's own controls (the status corner and the main-menu button),
 * so a press there is theirs: it never focuses the pane, and a double-click never opens a tab.
 */
describe('TabBar trailing slot', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
  })

  const trailing = createRawSnippet(() => ({
    render: () => '<button type="button" class="corner-member">Badge</button>',
  }))

  it('keeps a click and a double-click on a trailing control from reaching the bar', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const onNewTab = vi.fn()
    const onPaneFocus = vi.fn()
    mountTabBar(target, { paneId: 'right', trailing, onNewTab, onPaneFocus })
    await tick()

    const member = target.querySelector<HTMLButtonElement>('.tab-bar-trailing .corner-member')
    expect(member).not.toBeNull()
    member?.dispatchEvent(new MouseEvent('click', { bubbles: true, button: 0 }))
    member?.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, button: 0 }))

    expect(onPaneFocus).not.toHaveBeenCalled()
    expect(onNewTab).not.toHaveBeenCalled()
  })
})

/** The focused pane's bar carries the full accent band; the other pane's bar a faint one. */
describe('TabBar pane focus', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
  })

  it.each([
    [true, true],
    [false, false],
  ])('marks the bar pane-focused=%s', async (isPaneFocused, expected) => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mountTabBar(target, { isPaneFocused })
    await tick()

    expect(target.querySelector('.tab-bar')?.classList.contains('pane-focused')).toBe(expected)
  })
})

describe('TabBar narrow tabs', () => {
  let target: HTMLElement

  beforeEach(() => {
    document.body.innerHTML = ''
    target = document.createElement('div')
    document.body.appendChild(target)
  })

  it('keeps the close button on a comfortably wide tab', async () => {
    installLayoutMock({ '.tab': { clientWidth: 160 } })
    mountTabBar(target)
    await tick()

    expect(target.querySelectorAll('.tab.narrow')).toHaveLength(0)
  })

  it('marks a tab narrow once it is down to the threshold', async () => {
    const layout = installLayoutMock({ '.tab': { clientWidth: 160 } })
    mountTabBar(target)
    await tick()

    layout.resize('.tab', { clientWidth: 80 })
    await tick()

    expect(target.querySelectorAll('.tab.narrow')).toHaveLength(2)
  })

  it('gives the close button back when the tab grows again', async () => {
    const layout = installLayoutMock({ '.tab': { clientWidth: 40 } })
    mountTabBar(target)
    await tick()
    expect(target.querySelectorAll('.tab.narrow')).toHaveLength(2)

    layout.resize('.tab', { clientWidth: 160 })
    await tick()

    expect(target.querySelectorAll('.tab.narrow')).toHaveLength(0)
  })

  // The observer's first callback lands after the first paint, so an unmeasured
  // tab reads as 0 px wide. Treating that as "narrow" would blink every close
  // button out and back in on mount.
  it('treats an unmeasured tab as wide, not as zero-width', async () => {
    mountTabBar(target)
    await tick()

    expect(target.querySelectorAll('.tab')).toHaveLength(2)
    expect(target.querySelectorAll('.tab.narrow')).toHaveLength(0)
  })
})

/**
 * What the bar itself owes a tab drag: it hands presses to the controller, dims the tab
 * in flight, and stays quiet. The drag's own lifecycle is pinned in
 * `tab-drag-controller.svelte.test.ts`.
 */
describe('TabBar tab drag', () => {
  let target: HTMLElement
  let controller: TabDragController
  let tabs: TabState[]

  beforeEach(() => {
    vi.useFakeTimers()
    document.body.innerHTML = ''
    // Clear any hover suppression a previous test's keypress left on the tooltip module.
    document.dispatchEvent(new MouseEvent('mousemove'))
    target = document.createElement('div')
    document.body.appendChild(target)
    tabs = [makeTab('t1', '/Users/test/one'), makeTab('t2', '/Users/test/two'), makeTab('t3', '/Users/test/pin', true)]
    controller = dragControllerFor(tabs)
  })

  afterEach(() => {
    controller.destroy()
    vi.useRealTimers()
  })

  const tabEl = (index: number) => target.querySelectorAll<HTMLElement>('.tab')[index]

  function press(el: HTMLElement): void {
    el.dispatchEvent(
      new PointerEvent('pointerdown', {
        bubbles: true,
        button: 0,
        isPrimary: true,
        pointerId: 1,
        clientX: 10,
        clientY: 10,
      }),
    )
  }

  function moveTo(clientX: number): void {
    window.dispatchEvent(new PointerEvent('pointermove', { pointerId: 1, buttons: 1, clientX, clientY: 10 }))
  }

  function release(clientX: number): void {
    window.dispatchEvent(new PointerEvent('pointerup', { pointerId: 1, clientX, clientY: 10 }))
  }

  it('dims the tab being dragged, and only that one', async () => {
    mountTabBar(target, { tabs, controller })
    await tick()

    press(tabEl(1))
    moveTo(60)
    await tick()

    expect(tabEl(1).classList.contains('is-dragging')).toBe(true)
    expect(target.querySelectorAll('.tab.is-dragging')).toHaveLength(1)
    expect(controller.view).toMatchObject({ tabId: 't2', label: 'two' })
  })

  it('leaves a pressed tab alone until the pointer has travelled', async () => {
    mountTabBar(target, { tabs, controller })
    await tick()

    press(tabEl(1))
    moveTo(12)
    await tick()

    expect(target.querySelectorAll('.tab.is-dragging')).toHaveLength(0)
  })

  it('never drags a pinned tab', async () => {
    mountTabBar(target, { tabs, controller })
    await tick()

    press(tabEl(2))
    moveTo(60)
    await tick()

    expect(controller.view).toBeNull()
    expect(target.querySelectorAll('.tab.is-dragging')).toHaveLength(0)
  })

  it('switches tab on a plain click', async () => {
    const onTabSwitch = vi.fn()
    mountTabBar(target, { tabs, controller, onTabSwitch })
    await tick()

    press(tabEl(1))
    release(10)
    tabEl(1).click()

    expect(onTabSwitch).toHaveBeenCalledExactlyOnceWith('t2')
  })

  it('neither switches tab nor focuses the pane when the press was a drag', async () => {
    const onTabSwitch = vi.fn()
    const onPaneFocus = vi.fn()
    mountTabBar(target, { tabs, controller, onTabSwitch, onPaneFocus })
    await tick()

    press(tabEl(1))
    moveTo(60)
    release(60)
    tabEl(1).click()

    expect(onTabSwitch).not.toHaveBeenCalled()
    expect(onPaneFocus).not.toHaveBeenCalled()
  })

  it('shows a tab tooltip on hover when nothing is being dragged', async () => {
    mountTabBar(target, { tabs, controller })
    await tick()

    tabEl(0).dispatchEvent(new MouseEvent('mouseenter'))
    vi.advanceTimersByTime(500)

    expect(document.querySelector('.cmdr-tooltip.visible')?.textContent).toContain('/Users/test/one')
  })

  it('keeps tooltips quiet during a drag, even one whose delay had already started', async () => {
    mountTabBar(target, { tabs, controller })
    await tick()

    tabEl(1).dispatchEvent(new MouseEvent('mouseenter'))
    press(tabEl(1))
    moveTo(60)
    await tick()
    tabEl(0).dispatchEvent(new MouseEvent('mouseenter'))
    vi.advanceTimersByTime(500)

    expect(document.querySelector('.cmdr-tooltip.visible')).toBeNull()
  })
})
