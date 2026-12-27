import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import type { BarMenuView } from '#lib/ipc/bindings.js'
import MenuBar from '#lib/ui/MenuBar.svelte'
import { focusQuietly, focusWhenFree, QUIET_FOCUS_ATTRIBUTE } from './quiet-focus'

function region(): HTMLElement {
  const el = document.createElement('div')
  el.tabIndex = 0
  document.body.appendChild(el)
  return el
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('focusQuietly', () => {
  it('focuses the element, marked quiet and asking the browser for no ring', () => {
    const el = region()
    const focus = vi.spyOn(el, 'focus')
    focusQuietly(el, { preventScroll: true })
    expect(document.activeElement).toBe(el)
    expect(el.hasAttribute(QUIET_FOCUS_ATTRIBUTE)).toBe(true)
    expect(focus).toHaveBeenCalledWith({ preventScroll: true, focusVisible: false })
  })

  it('drops the mark once focus leaves, so a later Tab focus rings', () => {
    const el = region()
    focusQuietly(el)
    el.blur()
    expect(el.hasAttribute(QUIET_FOCUS_ATTRIBUTE)).toBe(false)
    el.focus()
    expect(el.hasAttribute(QUIET_FOCUS_ATTRIBUTE)).toBe(false)
  })

  it('leaves no mark behind when the element could not take focus', () => {
    const el = document.createElement('div')
    el.tabIndex = 0
    // Detached: focus() is a no-op, so no blur would ever clear a mark.
    focusQuietly(el)
    expect(el.hasAttribute(QUIET_FOCUS_ATTRIBUTE)).toBe(false)
  })
})

// What a load that lands late may do to focus. Regression anchor (#1487): the page focused itself
// as the file opened, which closed the menu a click had opened a moment before.
describe('focusWhenFree', () => {
  /** The viewer's container, focused as the page does on mount, with a scroller of its own inside. */
  function viewer(): { surface: HTMLElement; scroller: HTMLElement } {
    const surface = document.createElement('main')
    surface.className = 'viewer-container'
    surface.tabIndex = -1
    const scroller = document.createElement('div')
    scroller.tabIndex = 0
    surface.append(scroller)
    document.body.append(surface)
    surface.focus()
    return { surface, scroller }
  }

  const MENUS: BarMenuView[] = [
    {
      id: 'menu_file',
      title: { text: 'File' },
      rows: [
        { kind: 'item', id: 'close', label: { text: 'Close' }, shortcut: null, ariaKeyshortcuts: null, enabled: true },
      ],
    },
  ]

  /** Lets the menu's placement pass and its focus effect run. */
  async function settle(): Promise<void> {
    for (let i = 0; i < 4; i++) await tick()
  }

  async function openBarMenu(surface: HTMLElement): Promise<() => void> {
    const instance = mount(MenuBar, {
      target: surface,
      props: { menus: MENUS, onPick: () => {}, ariaLabel: 'Menu bar', flavor: 'desktop' },
    })
    await settle()
    surface
      .querySelector('[role="menubar"] > [role="menuitem"]')
      ?.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0 }))
    await settle()
    expect(document.querySelector('[data-command-menu="bar"]')).not.toBeNull()
    return () => void unmount(instance)
  }

  async function pressEscapeTwice(): Promise<void> {
    for (let press = 0; press < 2; press++) {
      const target = document.activeElement ?? document.body
      target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
      await settle()
    }
  }

  it('takes focus when nobody is using it', () => {
    const { surface, scroller } = viewer()
    focusWhenFree(scroller)
    expect(document.activeElement).toBe(scroller)
    focusWhenFree(surface)
    expect(document.activeElement).toBe(surface)
  })

  it('leaves an open bar menu open, and the view gets focus once the bar gives it back', async () => {
    const { surface, scroller } = viewer()
    const teardown = await openBarMenu(surface)
    focusWhenFree(scroller)
    await settle()
    expect(document.querySelector('[data-command-menu="bar"]')).not.toBeNull()
    await pressEscapeTwice()
    expect(document.querySelector('[data-command-menu="bar"]')).toBeNull()
    expect(document.activeElement).toBe(scroller)
    teardown()
  })

  it('leaves a text field being typed in, and an open picker', () => {
    const { surface } = viewer()
    const field = document.createElement('input')
    const picker = document.createElement('div')
    picker.setAttribute('role', 'listbox')
    picker.dataset.state = 'open'
    picker.tabIndex = 0
    surface.append(field, picker)
    for (const held of [field, picker]) {
      held.focus()
      focusWhenFree(surface)
      expect(document.activeElement).toBe(held)
    }
  })
})
