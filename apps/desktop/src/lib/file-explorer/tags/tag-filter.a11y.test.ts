/**
 * "Filter by tag…" on screen: a11y of each state, the keys end to end, and the host and slot that
 * open and close it. The rules are `tag-filter-model.test.ts`'s.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import { runMenuClaim } from '#lib/commands/menu-claims.js'
import { withCapabilities, withPlatform } from '#lib/platform/test-platform.js'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import { createTagFilterSlot, type TagFilterOpening } from '../pane/dialogs/tag-filter-slot.svelte'
import type { PaneTagFilter } from '../pane/type-to-jump/pane-tag-filter.svelte'
import { createReactiveTagFilter } from './test-tag-filter.svelte'
import { toggleTagFilter } from './tag-filter-opener'
import TagFilterHost from './TagFilterHost.svelte'
import TagFilterPopover from './TagFilterPopover.svelte'
import TagOptionRow from './TagOptionRow.svelte'

const mounted: ReturnType<typeof mount>[] = []

afterEach(async () => {
  for (const component of mounted.splice(0)) await unmount(component)
  document.body.replaceChildren()
})

function open(names: string[] | null, picked: string[] = []) {
  const anchor = document.createElement('div')
  document.body.append(anchor)
  const filter = createReactiveTagFilter(names, picked)
  const onClose = vi.fn()
  const onEditTags = vi.fn()
  const props = { anchor, filter, folderName: 'garden-shed', onClose, onEditTags }
  mounted.push(mount(TagFilterPopover, { target: document.body, props }))
  flushSync()
  return { filter, onClose, onEditTags }
}

const popover = () => document.querySelector('.ui-popover') as HTMLElement
const field = () => document.querySelector('input') as HTMLInputElement
const options = () => [...document.querySelectorAll('[role="option"]')]
const highlighted = () => document.querySelector('[aria-selected="true"] .name')?.textContent

function press(key: string, init: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init })
  ;(document.activeElement ?? field()).dispatchEvent(event)
  flushSync()
  return event
}

function type(text: string): void {
  field().value = text
  field().dispatchEvent(new Event('input', { bubbles: true }))
  flushSync()
}

describe('a tag row', () => {
  it.each([
    ['all', 'true'],
    ['some', 'mixed'],
    ['none', 'false'],
  ] as const)('says it is checked on %s as %s', async (checked, spoken) => {
    const list = document.body.appendChild(document.createElement('div'))
    list.setAttribute('role', 'listbox')
    list.setAttribute('aria-label', 'Tags')
    const props = { id: 'row-1', name: 'Red', color: 6, checked, highlighted: true, note: '3' }
    mounted.push(mount(TagOptionRow, { target: list, props: { ...props, onToggle: vi.fn(), onPoint: vi.fn() } }))
    flushSync()
    expect(options()[0].getAttribute('aria-checked')).toBe(spoken)
    await expectNoA11yViolations(list)
  })
})

describe('the popover', () => {
  it.each([
    ['unread', null],
    ['with no tags here', []],
    ['with tags', ['Red', 'Blue', 'To do']],
  ])('has no a11y violations %s', async (_state, names) => {
    open(names, ['Red'])
    await tick()
    await expectNoA11yViolations(popover())
  })

  it('takes focus itself with no field to give it to, and hands it to the field once the tags are in', async () => {
    const { filter } = open(null)
    await tick()
    await tick()
    expect(document.activeElement).toBe(popover())
    expect(popover().textContent).toContain('Reading tags…')

    filter.setNames(['Red'])
    flushSync()
    expect(document.activeElement).toBe(field())
  })

  it('names the folder, then how many tags any of which will do', () => {
    const { filter } = open(['Red', 'Blue'], ['Red'])
    const header = () => document.querySelector('.subtitle')?.textContent
    expect(header()).toBe('garden-shed')
    filter.setPicked(['Red', 'Blue'])
    flushSync()
    expect(header()).toBe('Any of 2 tags')
  })

  it('moves and wraps with the arrows, and Space picks the row', () => {
    const { filter } = open(['Red', 'Blue', 'To do'])
    field().focus()
    press('ArrowUp')
    expect(highlighted()).toBe('To do')
    press('ArrowDown')
    press('ArrowDown')
    expect(highlighted()).toBe('Blue')
    press(' ')
    expect(filter.toggled).toEqual(['Blue'])
    expect(options()[1].getAttribute('aria-checked')).toBe('true')
  })

  it('finds a tag, picks the match on Return, and closes on the next one', () => {
    const { filter, onClose } = open(['Red', 'Blue', 'To do'])
    field().focus()
    type('do')
    expect(options()).toHaveLength(1)
    expect(document.querySelector('.footer')?.textContent).toContain('Enter picks the match')
    press('Enter')
    expect(filter.toggled).toEqual(['To do'])
    expect(field().value).toBe('')
    expect(highlighted()).toBe('To do')
    expect(onClose).not.toHaveBeenCalled()
    press('Enter')
    expect(onClose).toHaveBeenCalledOnce()
  })

  it('leaves Space to the text once there is some, and says when no tag matches', () => {
    const { filter } = open(['Red'])
    field().focus()
    type('zz')
    expect(document.body.textContent).toContain('No tags match')
    press(' ')
    press('Enter')
    expect(filter.toggled).toEqual([])
  })

  it('offers "Clear tags" only with a pick', () => {
    const { filter } = open(['Red'], ['Red'])
    const clear = document.querySelector<HTMLButtonElement>('button.clear')
    clear?.click()
    flushSync()
    expect(filter.cleared).toBe(1)
    expect(document.querySelector('button.clear')).toBeNull()
  })

  it('closes on Esc and on a click outside, picks untouched', () => {
    const { filter, onClose } = open(['Red'], ['Red'])
    field().focus()
    press('Escape')
    document.body.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    expect(onClose).toHaveBeenCalledTimes(2)
    expect(filter.cleared).toBe(0)
  })
})

describe('⌃T in the popover', () => {
  beforeEach(() => withPlatform('macos'))
  beforeEach(() => withCapabilities('colorTags'))

  it('opens the tag editor where no file has a tag, from the key and from the menu', async () => {
    const { onEditTags } = open([])
    await tick()
    await tick()
    expect(press('t', { ctrlKey: true }).defaultPrevented).toBe(true)
    expect(onEditTags).toHaveBeenCalledOnce()
    expect(runMenuClaim('tags.edit')).toBe(true)
    expect(onEditTags).toHaveBeenCalledTimes(2)
  })

  it.each([
    ['still reads the tags', null],
    ['lists some', ['Red']],
  ])('leaves it alone while it %s', (_state, names) => {
    const { filter, onEditTags } = open(names)
    press('t', { ctrlKey: true })
    expect(runMenuClaim('tags.edit')).toBe(false)
    expect(onEditTags).not.toHaveBeenCalled()

    filter.setNames([])
    flushSync()
    expect(runMenuClaim('tags.edit')).toBe(true)
  })

  it('gives the key back once the popover is gone', async () => {
    open([])
    for (const component of mounted.splice(0)) await unmount(component)
    expect(runMenuClaim('tags.edit')).toBe(false)
  })
})

describe('the slot, the opener, and the host', () => {
  function setup() {
    const onRefocus = vi.fn()
    const slot = createTagFilterSlot({ onRefocus })
    const filter = createReactiveTagFilter(['Red'])
    const opening: TagFilterOpening = {
      anchor: document.body.appendChild(document.createElement('div')),
      listingId: 'listing-1',
      folderName: 'garden-shed',
      filter: filter as unknown as PaneTagFilter,
    }
    const pane = { getTagFilterOpening: vi.fn((): TagFilterOpening | null => opening), endJump: vi.fn() }
    const access = { getPaneRef: () => pane } as unknown as Parameters<typeof toggleTagFilter>[0]
    const dialogs = {
      get tagFilterProps() {
        return slot.opening
      },
      showTagFilter: slot.show,
      handleTagFilterClose: slot.closeAndRefocus,
    }
    return {
      slot,
      filter,
      pane,
      onRefocus,
      toggle: () => {
        toggleTagFilter(access, dialogs, 'left')
      },
    }
  }

  it('opens over an ended jump, and the same badge closes it, back to the file list', () => {
    const { slot, filter, pane, onRefocus, toggle } = setup()
    toggle()
    expect(pane.endJump).toHaveBeenCalledOnce()
    expect(slot.opening?.folderName).toBe('garden-shed')
    expect(filter.isPopoverOpen).toBe(true)
    toggle()
    expect(slot.opening).toBeNull()
    expect(filter.isPopoverOpen).toBe(false)
    expect(onRefocus).toHaveBeenCalledOnce()
  })

  it('does nothing where the rows can hold no tags', () => {
    const { slot, pane, toggle } = setup()
    pane.getTagFilterOpening.mockReturnValue(null)
    toggle()
    expect(slot.opening).toBeNull()
    expect(pane.endJump).not.toHaveBeenCalled()
  })

  it('goes once the pane is on another listing', () => {
    const { slot, filter, toggle } = setup()
    toggle()
    const onClose = vi.fn()
    mounted.push(
      mount(TagFilterHost, { target: document.body, props: { opening: slot.opening, onClose, onEditTags: vi.fn() } }),
    )
    flushSync()
    expect(onClose).not.toHaveBeenCalled()
    filter.setListing('listing-2')
    flushSync()
    expect(onClose).toHaveBeenCalledOnce()
  })
})
