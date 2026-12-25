/** The pane's corner: which badges show, the Filter badge as a button, and what each click does. */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import PaneBadges from './PaneBadges.svelte'
import { filterBadge } from './filter-badge-model'
import type { PaneTagFilter } from './pane-tag-filter.svelte'

const mounted: ReturnType<typeof mount>[] = []
afterEach(async () => {
  for (const component of mounted.splice(0)) await unmount(component)
  document.body.replaceChildren()
})

interface Setup {
  pattern?: string
  jump?: string
  canFilterByTag?: boolean
  isPopoverOpen?: boolean
  hasNoTagsHere?: boolean
}

function show({ pattern = '', jump = '', canFilterByTag = true, isPopoverOpen = false, hasNoTagsHere = false }: Setup) {
  const target = document.body.appendChild(document.createElement('div'))
  const session = { kind: null, clear: vi.fn(), clearFilter: vi.fn() }
  const onTogglePopover = vi.fn()
  const badge = filterBadge({
    pattern,
    hasTags: canFilterByTag,
    known: [{ name: 'Red', color: 6, count: 2 }],
    filteringTagKeys: [],
    usedFallback: false,
    hasCaret: false,
    isPopoverOpen,
  })
  const tagFilter = {
    wantsTags: canFilterByTag && pattern.startsWith('tag:'),
    badge,
    isPopoverOpen,
    hasNoTagsHere,
    canFilterByTag: () => canFilterByTag,
  } as unknown as PaneTagFilter
  mounted.push(
    mount(PaneBadges, {
      target,
      props: {
        jump: { buffer: jump, indicatorVisible: jump !== '', indicatorStale: false },
        filter: { pattern, isActive: () => pattern !== '' },
        session,
        tagFilter,
        onTogglePopover,
      },
    }),
  )
  flushSync()
  return { target, session, onTogglePopover }
}

const texts = (target: HTMLElement) =>
  [...target.querySelectorAll('.text')].map((el) => el.textContent.replaceAll(/\s+/g, ' ').trim())
const toggleOf = (target: HTMLElement) => target.querySelector<HTMLButtonElement>('[aria-haspopup="dialog"]')

describe('PaneBadges', () => {
  it('stacks the Jump badge above the Filter badge', async () => {
    const { target } = show({ pattern: 'tag:red ', jump: 'pe' })
    expect(texts(target)).toEqual(['Jump: pe', 'Filter: tag:red'])
    await expectNoA11yViolations(target)
  })

  it('drops the quick find hint from the Jump badge while a tag filters, which a search cannot take along', () => {
    const hintOf = (target: HTMLElement) => target.querySelector('.hint')
    expect(hintOf(show({ pattern: 'tag:red ', jump: 'pe' }).target)).toBeNull()
    expect(hintOf(show({ jump: 'pe' }).target)?.textContent).toContain('to search subfolders')
  })

  it('opens the popover from the badge without taking focus, and clears from the × beside it', () => {
    const { target, session, onTogglePopover } = show({ pattern: 'tag:red' })
    const toggle = toggleOf(target)
    const press = new MouseEvent('mousedown', { bubbles: true, cancelable: true })
    toggle?.dispatchEvent(press)
    expect(press.defaultPrevented).toBe(true)
    toggle?.click()
    expect(onTogglePopover).toHaveBeenCalledOnce()
    expect(session.clearFilter).not.toHaveBeenCalled()

    const clear = target.querySelector<HTMLButtonElement>('[aria-label="Clear filter"]')
    expect(toggle?.contains(clear)).toBe(false)
    clear?.click()
    expect(session.clearFilter).toHaveBeenCalledOnce()
    expect(onTogglePopover).toHaveBeenCalledOnce()
  })

  it('closes the popover along with the filter', () => {
    const { target, session, onTogglePopover } = show({ pattern: 'tag:red', isPopoverOpen: true })
    expect(toggleOf(target)?.getAttribute('aria-expanded')).toBe('true')
    target.querySelector<HTMLButtonElement>('[aria-label="Clear filter"]')?.click()
    expect(session.clearFilter).toHaveBeenCalledOnce()
    expect(onTogglePopover).toHaveBeenCalledOnce()
  })

  it('shows where to type under an open popover, but not where the folder has no tags', () => {
    expect(texts(show({ isPopoverOpen: true }).target)).toEqual(['Filter: tag:'])
    expect(texts(show({ isPopoverOpen: true, hasNoTagsHere: true }).target)).toEqual([])
    expect(texts(show({}).target)).toEqual([])
  })

  it('is no button where the drive holds no tags', () => {
    const { target } = show({ pattern: 'tag:re', canFilterByTag: false })
    expect(toggleOf(target)).toBeNull()
    expect(target.querySelector('.quiet')).toBeNull()
  })

  it('draws the tags an unfinished one can become, with their dots', () => {
    const { target } = show({ pattern: 'tag:r' })
    expect(target.querySelector('.candidate')?.textContent).toBe('Red')
    expect(target.querySelector('.quiet')?.textContent).toBe('r')
  })
})
