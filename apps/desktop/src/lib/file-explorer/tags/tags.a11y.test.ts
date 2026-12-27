/**
 * Tier 3 a11y tests for the tag editor's surfaces: the popover (a combobox driving a listbox
 * of tri-state options), the rename dialog, the apply's toast, and the host. Plus the popover's
 * keyboard contract end to end: Space stages, Return applies the staged edits in one call.
 */

import { describe, expect, it, vi, beforeEach } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import TagEditorPopover from './TagEditorPopover.svelte'
import TagRenameDialog from './TagRenameDialog.svelte'
import TagEditToast from './TagEditToast.svelte'
import TagEditorHost from './TagEditorHost.svelte'

const editTags = vi.fn((..._args: unknown[]) =>
  Promise.resolve({ status: 'ok', data: { data: { changed: 3, skipped: 0, operationId: 'op-1' }, timedOut: false } }),
)

type CountAnswer =
  | { status: 'ok'; data: { carrying: number; carryingTarget: number; mergeColor: number | null } }
  | { status: 'error'; error: { kind: string } }

const countTagRename = vi.fn((..._args: unknown[]): Promise<CountAnswer> =>
  Promise.resolve({ status: 'ok', data: { carrying: 6, carryingTarget: 0, mergeColor: null } }),
)

const SELECTION = {
  data: {
    itemCount: 3,
    unreadable: 0,
    gone: 0,
    tags: [
      { name: 'Red', color: 6, count: 3 },
      { name: 'Project Alpha', color: 0, count: 2 },
    ],
  },
  timedOut: false,
}

const getTagsOnSelection = vi.fn((..._args: unknown[]) => Promise.resolve(SELECTION))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getTagsOnSelection: (...args: unknown[]) => getTagsOnSelection(...args),
  getTagSuggestions: vi.fn(() => Promise.resolve([{ name: 'Archive', color: 1 }])),
  editTags: (...args: unknown[]) => editTags(...args),
  countTagRename: (...args: unknown[]) => countTagRename(...args),
  cancelTagRenameCount: vi.fn(() => Promise.resolve()),
  rollbackOperation: vi.fn(() => Promise.resolve({ inverseOpId: 'op-2' })),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await tick()
    await Promise.resolve()
  }
}

function mountPopover() {
  const anchor = document.createElement('div')
  document.body.appendChild(anchor)
  const onClose = vi.fn()
  const onApplied = vi.fn()
  const component = mount(TagEditorPopover, {
    target: document.body,
    props: {
      anchor,
      listingId: 'l1',
      paths: ['/a', '/b', '/c'],
      itemName: null,
      onClose,
      onApplied,
      onRename: vi.fn(),
    },
  })
  return { component, anchor, onClose, onApplied }
}

function press(target: Element, key: string, init: KeyboardEventInit = {}): void {
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }))
}

describe('tag editor popover', () => {
  beforeEach(() => {
    editTags.mockClear()
  })

  it('has no a11y violations, and its rows carry the tri-state', async () => {
    const { component, anchor } = mountPopover()
    await settle()
    const popover = document.querySelector('[data-testid="tag-editor"]') as HTMLElement
    await expectNoA11yViolations(popover)
    const options = [...popover.querySelectorAll('[role="option"]')]
    expect(options.map((o) => o.getAttribute('aria-checked'))).toEqual(['true', 'mixed', 'false'])
    await unmount(component)
    anchor.remove()
  })

  it('stages with Space and applies every staged edit with one Return', async () => {
    const { component, anchor, onApplied, onClose } = mountPopover()
    await settle()
    const field = document.querySelector('[role="combobox"]') as HTMLInputElement
    press(field, 'ArrowDown') // Project Alpha (mixed)
    press(field, ' ') // → all
    await tick()
    press(field, 'ArrowDown') // Archive (none)
    press(field, ' ') // → all
    await tick()
    press(field, 'Enter')
    await settle()
    expect(editTags).toHaveBeenCalledTimes(1)
    expect(editTags.mock.calls[0]).toEqual([
      'l1',
      ['/a', '/b', '/c'],
      [
        { kind: 'add', name: 'Project Alpha', color: 0 },
        { kind: 'add', name: 'Archive', color: 1 },
      ],
    ])
    expect(onApplied).toHaveBeenCalledWith({ changed: 3, skipped: 0, operationId: 'op-1' })
    expect(onClose).toHaveBeenCalled()
    await unmount(component)
    anchor.remove()
  })

  it('marks the highlighted row as the one selected option, its tag state by aria-checked', async () => {
    const { component, anchor } = mountPopover()
    await settle()
    const listbox = document.querySelector('[role="listbox"]') as HTMLElement
    // A multi-select listbox reads `aria-selected` as "picked", which here only means highlighted.
    expect(listbox.getAttribute('aria-multiselectable')).toBeNull()
    const selected = [...listbox.querySelectorAll('[role="option"]')].map((o) => o.getAttribute('aria-selected'))
    expect(selected).toEqual(['true', 'false', 'false'])
    await unmount(component)
    anchor.remove()
  })

  it('opens the rename on ⌘R matched by key, as the app matches every shortcut', async () => {
    const anchor = document.createElement('div')
    document.body.appendChild(anchor)
    const onRename = vi.fn()
    const component = mount(TagEditorPopover, {
      target: document.body,
      props: { anchor, listingId: 'l1', paths: ['/a'], itemName: 'a', onClose: vi.fn(), onApplied: vi.fn(), onRename },
    })
    await settle()
    const field = document.querySelector('[role="combobox"]') as HTMLInputElement
    // No `code`: a synthetic press, or a layout whose R key sits elsewhere.
    press(field, 'r', { metaKey: true })
    expect(onRename).toHaveBeenCalledWith(expect.objectContaining({ name: 'Red' }))
    await unmount(component)
    anchor.remove()
  })

  it('applies again after an apply that threw', async () => {
    const { component, anchor } = mountPopover()
    await settle()
    const field = document.querySelector('[role="combobox"]') as HTMLInputElement
    press(field, 'ArrowDown')
    press(field, ' ')
    await tick()
    editTags.mockImplementationOnce(() => Promise.reject(new Error('ipc down')))
    press(field, 'Enter')
    await settle()
    press(field, 'Enter')
    await settle()
    expect(editTags).toHaveBeenCalledTimes(2)
    await unmount(component)
    anchor.remove()
  })

  it('says it’s still reading when the read timed out, offers no row as absent, and retries', async () => {
    getTagsOnSelection.mockImplementationOnce(() =>
      Promise.resolve({ data: { itemCount: 3, unreadable: 0, gone: 0, tags: [] }, timedOut: true }),
    )
    const { component, anchor } = mountPopover()
    await settle()
    const popover = document.querySelector('[data-testid="tag-editor"]') as HTMLElement
    expect(popover.textContent).toContain('Still reading')
    expect(popover.querySelectorAll('[role="option"]').length).toBe(0)
    const field = popover.querySelector('[role="combobox"]') as HTMLInputElement
    press(field, 'Enter')
    await settle()
    expect(editTags).not.toHaveBeenCalled()
    const retry = [...popover.querySelectorAll('button')].find((b) => b.textContent.includes('Try again'))
    retry?.click()
    await settle()
    expect(popover.textContent).not.toContain('Still reading')
    expect(popover.querySelectorAll('[role="option"]').length).toBe(3)
    await unmount(component)
    anchor.remove()
  })

  it('picks an existing tag on Return instead of making a near-duplicate', async () => {
    const { component, anchor } = mountPopover()
    await settle()
    const field = document.querySelector('[role="combobox"]') as HTMLInputElement
    field.value = 'archive'
    field.dispatchEvent(new Event('input', { bubbles: true }))
    await tick()
    expect(document.body.textContent).not.toContain('Create “archive”')
    press(field, 'Enter')
    await tick()
    const archive = [...document.querySelectorAll('[role="option"]')].find((o) => o.textContent.includes('Archive'))
    expect(archive?.getAttribute('aria-checked')).toBe('true')
    await unmount(component)
    anchor.remove()
  })
})

describe('rename dialog', () => {
  it('has no a11y violations and repeats the count on its button', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const component = mount(TagRenameDialog, {
      target,
      props: {
        tag: { name: 'Projct Alpha' },
        volumeId: 'root',
        folderPath: '/Users/test_user_1/Projects',
        onConfirm: vi.fn(),
        onCancel: vi.fn(),
      },
    })
    await settle()
    await expectNoA11yViolations(target)
    expect(target.querySelector('[data-testid="tag-rename-count"]')?.textContent).toContain('6')
    await unmount(component)
    target.remove()
  })

  function mountDialog(name: string) {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const component = mount(TagRenameDialog, {
      target,
      props: {
        tag: { name },
        volumeId: 'smb-1',
        folderPath: '/Volumes/testnas/share',
        onConfirm: vi.fn(),
        onCancel: vi.fn(),
      },
    })
    return {
      target,
      line: () => target.querySelector('[data-testid="tag-rename-count"]')?.textContent ?? '',
      done: async () => {
        await unmount(component)
        target.remove()
      },
    }
  }

  it.each([
    ['notSearchableHere', 'can’t be searched'],
    ['spotlightTimedOut', 'took too long'],
    ['spotlightUnavailable', 'Spotlight couldn’t'],
    ['couldNotCount', 'Couldn’t count'],
  ])('says why a %s count has no number, instead of counting forever', async (kind, words) => {
    countTagRename.mockImplementationOnce(() => Promise.resolve({ status: 'error', error: { kind } }))
    const dialog = mountDialog('Work')
    await settle()
    expect(dialog.line()).not.toContain('Counting')
    expect(dialog.line()).toContain(words)
    await dialog.done()
  })

  it('names the merged tag’s color as the count found it, never “None” when files carry one', async () => {
    countTagRename.mockImplementation(() =>
      Promise.resolve({ status: 'ok', data: { carrying: 2, carryingTarget: 3, mergeColor: 4 } }),
    )
    const dialog = mountDialog('Projct Alpha')
    await settle()
    const input = dialog.target.querySelector('input') as HTMLInputElement
    input.value = 'Unknown To Suggestions'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    await settle()
    const warning = dialog.target.querySelector('[data-testid="tag-rename-merge"]')?.textContent ?? ''
    expect(warning).toContain('Blue')
    expect(warning).not.toContain('None')
    countTagRename.mockReset()
    countTagRename.mockImplementation(() =>
      Promise.resolve({ status: 'ok', data: { carrying: 6, carryingTarget: 0, mergeColor: null } }),
    )
    await dialog.done()
  })
})

describe('apply toast and host', () => {
  it('has no a11y violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    const toast = mount(TagEditToast, { target, props: { toastId: 't', changed: 2, operationId: 'op-1' } })
    const host = mount(TagEditorHost, {
      target,
      props: {
        editor: null,
        rename: null,
        onEditorClose: vi.fn(),
        onRename: vi.fn(),
        onRenameConfirm: vi.fn(),
        onRenameCancel: vi.fn(),
      },
    })
    await tick()
    await expectNoA11yViolations(target)
    await unmount(toast)
    await unmount(host)
    target.remove()
  })
})
