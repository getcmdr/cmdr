/**
 * The Full view's column header, mounted on its own.
 *
 * The load-bearing part is which TRACKS it emits: the header and the data rows share
 * one `grid-template-columns`, so a header that renders a cell the rows don't (or vice
 * versa) drifts every column to its right. These pin the two conditional tracks (Git,
 * Ext) against the same conditions `FullList` uses to build the template, plus the
 * scrollbar-width compensation that keeps the header aligned from outside the scroller.
 */

import { afterEach, beforeEach, describe, it, expect, vi } from 'vitest'
import { mount, tick } from 'svelte'
import FullListHeader from './FullListHeader.svelte'
import type { SortColumn } from '../types'
import type { DateColumn } from '../displayed-date'
import type { ColumnId, OptionalColumn } from './full-list-column-model'
import type { ColumnLayout } from './full-list-column-widths'
import type { MenuAnchor } from '#lib/tauri-commands/index.js'
import { movePaneChromeFocus } from '../pane/chrome/pane-chrome'
import { withPlatform } from '#lib/platform/test-platform.js'
import { resetShortcut, setShortcut } from '#lib/shortcuts/index.js'

function mountHeader(props: Partial<Parameters<typeof mountHeaderRaw>[0]> = {}) {
  return mountHeaderRaw({
    gridTemplate: '16px 1fr 60px 115px 80px',
    isFocused: true,
    sortBy: 'name',
    sortOrder: 'ascending' as const,
    dateColumn: 'modified' as const,
    dateFallbackNote: undefined,
    showExtensionInName: false,
    shownColumns: ['ext', 'size', 'date'] as OptionalColumn[],
    layout: { gridTemplate: '', tracks: [] },
    iconWidth: 16,
    skipTransition: false,
    scrollbarWidth: 0,
    ...props,
  })
}

function mountHeaderRaw(props: {
  gridTemplate: string
  isFocused: boolean
  sortBy: SortColumn | null
  sortOrder: 'ascending' | 'descending'
  dateColumn: DateColumn
  dateFallbackNote: string | undefined
  showExtensionInName: boolean
  shownColumns: readonly OptionalColumn[]
  layout: ColumnLayout
  iconWidth: number
  onColumnMove?: (column: OptionalColumn, toIndex: number) => boolean
  onResizeNudge?: (column: ColumnId, delta: number) => number | null
  skipTransition: boolean
  scrollbarWidth: number
  clearsSortLabel?: string
  onSortChange?: (column: SortColumn) => void
  onSortMenu?: (anchor: MenuAnchor | null) => Promise<void>
}) {
  const target = document.createElement('div')
  document.body.append(target)
  mount(FullListHeader, { target, props })
  return target
}

/** The column labels, in DOM order. Covers both sort triggers and static labels. */
function labels(target: HTMLElement): (string | null)[] {
  return [...target.querySelectorAll('.sortable-header .label')].map((el) => el.textContent)
}

describe('columns', () => {
  it('renders the default four sort triggers', () => {
    expect(labels(mountHeader())).toEqual(['Name', 'Ext', 'Size', 'Modified'])
  })

  it('adds a Git cell only when the column is on', () => {
    expect(mountHeader().querySelector('.header-git')).toBeNull()
    expect(
      mountHeader({ shownColumns: ['git', 'ext', 'size', 'date'] as OptionalColumn[] }).querySelector('.header-git'),
    ).toBeTruthy()
  })

  it('folds Ext into the Name track when the extension rides in the name', () => {
    const target = mountHeader({ showExtensionInName: true })

    // Same four labels, but Name and Ext now share the single `1fr` track, so the
    // Ext trigger costs the pane no column width.
    expect(labels(target)).toEqual(['Name', 'Ext', 'Size', 'Modified'])
    expect(target.querySelectorAll('.header-name-ext .sortable-header')).toHaveLength(2)
  })

  it('keeps Ext as its own track otherwise', () => {
    const target = mountHeader({ showExtensionInName: false })

    expect(target.querySelector('.header-name-ext')).toBeNull()
  })

  it('drops the date cell, menu button included, with its column', () => {
    const target = mountHeader({
      shownColumns: ['ext', 'size'] as OptionalColumn[],
      gridTemplate: '16px 1fr 28px 115px',
    })

    expect(labels(target)).toEqual(['Name', 'Ext', 'Size'])
    expect(target.querySelector('.header-date')).toBeNull()
  })

  it('labels the Tags and Attributes tracks in column order, and drops Size when it’s hidden', () => {
    const target = mountHeader({ shownColumns: ['ext', 'tags', 'date', 'attributes'] as OptionalColumn[] })
    const cells = [...target.querySelectorAll('.header-row > :not(.column-resize-handle):not(.header-icon)')]
    expect(cells.map((el) => (el.querySelector('.label') ?? el).textContent.trim())).toEqual([
      'Name',
      'Ext',
      'Tags',
      'Modified',
      'Attributes',
    ])
  })

  it('mirrors the grid template it was handed', () => {
    const target = mountHeader({ gridTemplate: '16px 1fr 28px 115px 80px' })

    expect(target.querySelector('.header-row')?.getAttribute('style')).toContain(
      'grid-template-columns: 16px 1fr 28px 115px 80px',
    )
  })
})

describe('sorting', () => {
  it('marks the sorted column active and leaves the rest alone', () => {
    const target = mountHeader({ sortBy: 'size' })
    const active = [...target.querySelectorAll('.sortable-header')].filter((el) => el.classList.contains('is-active'))

    expect(active).toHaveLength(1)
    expect(active[0].querySelector('.label')?.textContent).toBe('Size')
  })

  it('reports the clicked column', () => {
    const clicked: SortColumn[] = []
    const target = mountHeader({
      onSortChange: (column: SortColumn) => {
        clicked.push(column)
      },
    })

    target.querySelectorAll<HTMLButtonElement>('button.sortable-header').forEach((button) => {
      button.click()
    })

    expect(clicked).toEqual(['name', 'extension', 'size', 'modified'])
  })

  it('stays clickable with no handler wired', () => {
    const target = mountHeader()

    expect(() => {
      target.querySelector<HTMLButtonElement>('button.sortable-header')?.click()
    }).not.toThrow()
  })
})

/**
 * A pane whose rows do NOT follow its sort (`sortable={false}`, today the
 * search-results snapshot pane) must not claim one. The labels and their column
 * tracks stay; the button semantics, the active column, and the direction arrow
 * all go, because a click here would do nothing and the arrow would name an order
 * the rows are not in.
 */
/**
 * A pane in NO column's order: the search-results pane before its header is ever
 * clicked, showing the search engine's ranked rows. Every header still sorts,
 * because a click is what puts the pane in a column's order.
 */
describe('a pane in no column order', () => {
  it('keeps the four column labels', () => {
    expect(labels(mountHeader({ sortBy: null }))).toEqual(['Name', 'Ext', 'Size', 'Modified'])
  })

  it('keeps every header clickable, because a click is what sorts the pane', () => {
    expect(mountHeader({ sortBy: null }).querySelectorAll('button.sortable-header')).toHaveLength(4)
  })

  it('lights no column and draws no direction arrow', () => {
    const target = mountHeader({ sortBy: null })

    expect(target.querySelector('.sortable-header.is-active')).toBeNull()
    expect(target.querySelector('.sort-indicator:not(.invisible)')).toBeNull()
  })

  it('still folds Ext into the Name track when the extension rides in the name', () => {
    const target = mountHeader({ sortBy: null, showExtensionInName: true })

    expect(labels(target)).toEqual(['Name', 'Ext', 'Size', 'Modified'])
    expect(target.querySelectorAll('.header-name-ext .sortable-header')).toHaveLength(2)
  })
})

/** A ⌘⌃⇧← / → keypress (the tab-move keys, which move a focused column header) on `el`. */
function pressMoveKey(el: Element, key: 'ArrowLeft' | 'ArrowRight'): KeyboardEvent {
  const event = new KeyboardEvent('keydown', {
    key,
    metaKey: true,
    ctrlKey: true,
    shiftKey: true,
    bubbles: true,
    cancelable: true,
  })
  el.dispatchEvent(event)
  return event
}

describe('column order', () => {
  beforeEach(() => withPlatform('macos'))

  it('draws the cells in the order it was handed, Name first', () => {
    const target = mountHeader({ shownColumns: ['date', 'ext', 'size'] as OptionalColumn[] })
    const cells = [...target.querySelectorAll('.header-row > :not(.column-resize-handle):not(.header-icon)')]
    expect(cells.map((el) => (el.querySelector('.label') ?? el).textContent.trim())).toEqual([
      'Name',
      'Modified',
      'Ext',
      'Size',
    ])
  })

  it('moves the focused header one step with the tab-move keys, keeps focus on it, and says where it went', async () => {
    const onColumnMove = vi.fn(() => true)
    const target = mountHeader({ onColumnMove })
    await tick()
    const size = target.querySelector<HTMLButtonElement>('button[data-column="size"]')
    size?.focus()

    const event = pressMoveKey(size as Element, 'ArrowLeft')
    expect(onColumnMove).toHaveBeenCalledWith('size', 0)
    expect(event.defaultPrevented).toBe(true)
    await tick()
    expect(document.activeElement).toBe(size)
    await new Promise((resolve) => setTimeout(resolve, 100))
    await tick()
    expect(target.querySelector('[data-live-announcer]')?.textContent).toBe('Moved the Size column to position 2 of 4')
  })

  it('moves the date column from its menu button too, and right as well as left', async () => {
    const onColumnMove = vi.fn(() => true)
    const target = mountHeader({ onColumnMove })
    await tick()
    pressMoveKey(target.querySelector('.header-date button') as Element, 'ArrowLeft')
    pressMoveKey(target.querySelector('button[data-column="ext"]') as Element, 'ArrowRight')
    expect(onColumnMove.mock.calls).toEqual([
      ['date', 1],
      ['ext', 1],
    ])
  })

  it('claims the keys on Name, which stays first, and says so', async () => {
    const onColumnMove = vi.fn(() => true)
    const target = mountHeader({ onColumnMove })
    await tick()
    const event = pressMoveKey(target.querySelector('button[data-column="name"]') as Element, 'ArrowRight')
    expect(onColumnMove).not.toHaveBeenCalled()
    expect(event.defaultPrevented).toBe(true)
    await new Promise((resolve) => setTimeout(resolve, 100))
    await tick()
    expect(target.querySelector('[data-live-announcer]')?.textContent).toBe('The Name column always comes first')
  })

  it('leaves the keys alone where the columns aren’t the user’s to move', () => {
    const target = mountHeader()
    const event = pressMoveKey(target.querySelector('button[data-column="size"]') as Element, 'ArrowLeft')
    expect(event.defaultPrevented).toBe(false)
  })
})

/** A pane-divider keypress (⌃⌥← / ⌃⌥→ by default), which resizes a focused column header. */
function pressResizeKey(el: Element | null, key: string, init: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent('keydown', {
    key,
    ctrlKey: true,
    altKey: true,
    bubbles: true,
    cancelable: true,
    ...init,
  })
  el?.dispatchEvent(event)
  return event
}

describe('resizing a column from the keyboard', () => {
  beforeEach(() => withPlatform('macos'))
  afterEach(() => {
    vi.useRealTimers()
    resetShortcut('pane.moveDividerRight')
  })

  it('resizes the focused header’s column 10 px a press, and claims the key from the divider', async () => {
    const onResizeNudge = vi.fn(() => 100)
    const target = mountHeader({ onResizeNudge })
    await tick()
    const reachedPane = vi.fn()
    document.addEventListener('keydown', reachedPane)

    const events = [
      pressResizeKey(target.querySelector('button[data-column="size"]'), 'ArrowLeft'),
      pressResizeKey(target.querySelector('button[data-column="name"]'), 'ArrowRight'),
      pressResizeKey(target.querySelector('.header-date button'), 'ArrowRight', { repeat: true }),
    ]

    expect(onResizeNudge.mock.calls).toEqual([
      ['size', -10],
      ['name', 10],
      ['date', 10],
    ])
    expect(events.every((e) => e.defaultPrevented)).toBe(true)
    document.removeEventListener('keydown', reachedPane)
    expect(reachedPane).not.toHaveBeenCalled()
  })

  it('claims the key at the column’s limit too, and says nothing', async () => {
    vi.useFakeTimers()
    const target = mountHeader({ onResizeNudge: () => null })
    await tick()
    const event = pressResizeKey(target.querySelector('button[data-column="size"]'), 'ArrowLeft')
    expect(event.defaultPrevented).toBe(true)
    await vi.advanceTimersByTimeAsync(2000)
    expect(target.querySelector('[data-live-announcer]')?.textContent).toBe('')
  })

  it('follows a rebound key', async () => {
    setShortcut('pane.moveDividerRight', 0, '⌃⌥L')
    const onResizeNudge = vi.fn(() => 100)
    const target = mountHeader({ onResizeNudge })
    await tick()
    const size = target.querySelector('button[data-column="size"]')
    expect(pressResizeKey(size, 'ArrowRight').defaultPrevented).toBe(false)
    expect(pressResizeKey(size, 'l', { code: 'KeyL' }).defaultPrevented).toBe(true)
    expect(onResizeNudge.mock.calls).toEqual([['size', 10]])
  })

  it('says the width once, when the presses stop', async () => {
    vi.useFakeTimers()
    let width = 100
    const target = mountHeader({ onResizeNudge: (_column, delta) => (width += delta) })
    await tick()
    const said: string[] = []
    const region = target.querySelector('[data-live-announcer]') as Element
    const observer = new MutationObserver(() => {
      if (region.textContent !== '') said.push(region.textContent)
    })
    observer.observe(region, { childList: true, characterData: true, subtree: true })
    const size = target.querySelector('button[data-column="size"]')
    for (let i = 0; i < 5; i++) {
      pressResizeKey(size, 'ArrowRight', { repeat: i > 0 })
      await vi.advanceTimersByTimeAsync(100)
    }
    expect(said).toEqual([])
    await vi.advanceTimersByTimeAsync(2000)
    expect(said).toEqual(['The Size column is 150 pixels wide'])
    observer.disconnect()
  })

  it('names the keys in the header’s tooltip, but only where they resize', async () => {
    vi.useFakeTimers()
    const tooltipOf = async (props: Parameters<typeof mountHeader>[0]) => {
      const button = mountHeader(props).querySelector('button[data-column="size"]')
      await tick()
      button?.dispatchEvent(new FocusEvent('focus'))
      await vi.advanceTimersByTimeAsync(1000)
      const text = document.querySelector('.cmdr-tooltip .cmdr-tooltip-text')?.textContent
      button?.dispatchEvent(new FocusEvent('blur'))
      await vi.advanceTimersByTimeAsync(1000)
      return text
    }
    expect(await tooltipOf({ onResizeNudge: () => null })).toBe(
      'With this header focused, ⌃⌥← and ⌃⌥→ resize the column\n\nSort by size',
    )
    expect(await tooltipOf({})).toBe('Sort by size')
  })

  it('leaves the keys to the divider where the widths aren’t the user’s to set', () => {
    const target = mountHeader()
    const event = pressResizeKey(target.querySelector('button[data-column="size"]'), 'ArrowLeft')
    expect(event.defaultPrevented).toBe(false)
  })
})

describe('transition suppression', () => {
  it('drops the width transition for the first paint after a navigation', () => {
    expect(mountHeader({ skipTransition: true }).querySelector('.header-row.no-transition')).toBeTruthy()
    expect(mountHeader({ skipTransition: false }).querySelector('.header-row.no-transition')).toBeNull()
  })
})

/**
 * The header renders OUTSIDE the rows' scroll container (so the scrollbar starts below
 * it), which means it no longer loses the scrollbar's width the way the rows do. It has
 * to re-add that width on the right, or every column drifts under "Always show scroll
 * bars". Overlay scrollbars report 0 and must add nothing.
 */
describe('scrollbar-width compensation', () => {
  /**
   * The width reaches the stylesheet's `padding-right: calc(…)` as a custom property,
   * so this reads the property rather than the resolved padding: jsdom computes no
   * cascade, and its CSS parser drops a `calc()` that contains a `var()` outright.
   */
  function scrollbarVar(target: HTMLElement): string {
    return target.querySelector<HTMLElement>('.header-row')?.style.getPropertyValue('--spacing-scrollbar-width') ?? ''
  }

  it('adds nothing for overlay scrollbars', () => {
    expect(scrollbarVar(mountHeader({ scrollbarWidth: 0 }))).toBe('0px')
  })

  it('reserves the scrollbar width when the scroller has a classic scrollbar', () => {
    expect(scrollbarVar(mountHeader({ scrollbarWidth: 15 }))).toBe('15px')
  })
})

/** The date header's button (the last sort trigger). */
function dateHeader(target: HTMLElement): HTMLButtonElement {
  const buttons = target.querySelectorAll<HTMLButtonElement>('button.sortable-header')
  return buttons[buttons.length - 1]
}

/**
 * The date header sorts by the date the pane ASKED for, so a click flips that sort's
 * order, even in a fallback where the cells show Modified.
 */
describe('date header click', () => {
  it.each<[SortColumn, DateColumn, SortColumn]>([
    ['created', 'created', 'created'],
    ['added', 'added', 'added'],
    // A fallback: Added asked for, Modified shown. The click still flips Added.
    ['added', 'modified', 'added'],
    ['name', 'modified', 'modified'],
    ['size', 'modified', 'modified'],
  ])('sorts a pane asking for %s (showing %s) by %s', (sortBy, dateColumn, expected) => {
    const clicked: SortColumn[] = []
    const target = mountHeader({ sortBy, dateColumn, onSortChange: (column: SortColumn) => clicked.push(column) })

    dateHeader(target).click()

    expect(clicked).toEqual([expected])
  })
})

/** A header whose Sort by menu stays open until the test closes it, recording each open's anchor. */
function mountWithMenu(props: Partial<Parameters<typeof mountHeaderRaw>[0]> = {}) {
  const opens: (MenuAnchor | null)[] = []
  let close: () => void = () => {}
  const target = mountHeader({
    onSortMenu: (anchor: MenuAnchor | null) => {
      opens.push(anchor)
      // The popup blocks in Rust until it closes.
      return new Promise<void>((resolve) => {
        close = resolve
      })
    },
    ...props,
  })
  const menuButton = target.querySelector<HTMLButtonElement>('.date-sort-menu-button')
  if (!menuButton) throw new Error('no menuButton')
  menuButton.getBoundingClientRect = () => new DOMRect(300, 10, 12, 18)
  return {
    target,
    menuButton,
    opens,
    close: () => {
      close()
    },
  }
}

describe('the date Sort by menu', () => {
  it('puts a menu button in the date track, named for what it does', () => {
    const { menuButton } = mountWithMenu()

    expect(menuButton.closest('.header-date')).toBeTruthy()
    expect(menuButton.getAttribute('aria-label')).toBe('Choose a date to sort by')
    expect(menuButton.getAttribute('aria-haspopup')).toBe('menu')
    expect(menuButton.getAttribute('aria-expanded')).toBe('false')
    // ❌ No roving tabindex in pane chrome: WebKit would make the button mouse-focusable.
    expect(menuButton.hasAttribute('tabindex')).toBe(false)
  })

  it('keeps the four sort triggers as the only sort buttons', () => {
    expect(mountWithMenu({ sortBy: null }).target.querySelectorAll('button.sortable-header')).toHaveLength(4)
  })

  it('opens the menu anchored under itself on a click', () => {
    const { menuButton, opens } = mountWithMenu()

    menuButton.click()

    expect(opens).toEqual([{ x: 300, y: 28 }])
  })

  it.each(['Enter', ' '])('opens on %j without a click, keeping focus for the next press', (key) => {
    const { target, menuButton, opens } = mountWithMenu()
    let clicks = 0
    target.addEventListener('click', () => {
      clicks++
    })
    menuButton.focus()

    const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
    menuButton.dispatchEvent(event)

    expect(opens).toEqual([{ x: 300, y: 28 }])
    expect(event.defaultPrevented).toBe(true)
    expect(clicks).toBe(0)
    expect(document.activeElement).toBe(menuButton)
  })

  it('says the menu is open until it closes', async () => {
    const { menuButton, close } = mountWithMenu()

    menuButton.click()
    await tick()
    expect(menuButton.getAttribute('aria-expanded')).toBe('true')

    close()
    await vi.waitFor(() => {
      expect(menuButton.getAttribute('aria-expanded')).toBe('false')
    })
  })

  it('opens the same menu at the pointer on a right-click anywhere on the header', () => {
    const { target, opens } = mountWithMenu()
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })

    target.querySelector('.label')?.dispatchEvent(event)

    expect(opens).toEqual([null])
    expect(event.defaultPrevented).toBe(true)
  })

  // The menuButton sits left of the date header, so → reaches it from Size and goes on to the date.
  it('joins the header toolbar’s arrow-key walk between Size and the date header', () => {
    const scope = document.createElement('div')
    scope.setAttribute('data-pane-chrome-scope', '')
    document.body.append(scope)
    const { target, menuButton } = mountWithMenu()
    scope.append(target)
    const size = [...target.querySelectorAll<HTMLButtonElement>('button')].find((b) => b.textContent.includes('Size'))
    size?.focus()

    const pressRight = (): boolean => {
      const event = new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, cancelable: true })
      Object.defineProperty(event, 'target', { value: document.activeElement })
      return movePaneChromeFocus(event)
    }

    expect(pressRight()).toBe(true)
    expect(document.activeElement).toBe(menuButton)
    expect(pressRight()).toBe(true)
    expect(document.activeElement).toBe(dateHeader(target))
  })
})
