/**
 * The apply's toast (its Undo and the two ways that ends) and the host's wiring: what it
 * renders for each slot and when it raises the toast.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { clearAllToasts, getToasts } from '#lib/ui/toast/index.js'
import { RollbackRefusalFailure } from '#lib/operation-log/rollback-refusal.js'
import TagEditToast from './TagEditToast.svelte'
import TagEditorHost from './TagEditorHost.svelte'
import TagFilterHost from './TagFilterHost.svelte'
import { createTagEditorSlots, type TagRenameOpening } from '../pane/dialogs/tag-editor-slots.svelte'
import { createTagFilterSlot, type TagFilterOpening } from '../pane/dialogs/tag-filter-slot.svelte'

const rollbackOperation = vi.fn((..._args: unknown[]) => Promise.resolve({ inverseOpId: 'op-2' }))

vi.mock('#lib/tauri-commands/index.js', () => ({
  rollbackOperation: (...args: unknown[]) => rollbackOperation(...args),
  getTagsOnSelection: vi.fn(() =>
    Promise.resolve({
      data: { itemCount: 1, unreadable: 0, gone: 0, tags: [{ name: 'Red', color: 6, count: 1 }] },
      timedOut: false,
    }),
  ),
  getTagSuggestions: vi.fn(() => Promise.resolve([])),
  editTags: vi.fn(() =>
    Promise.resolve({ status: 'ok', data: { data: { changed: 2, skipped: 0, operationId: 'op-9' }, timedOut: false } }),
  ),
  countTagRename: vi.fn(() =>
    Promise.resolve({ status: 'ok', data: { carrying: 4, carryingTarget: 0, mergeColor: null } }),
  ),
  cancelTagRenameCount: vi.fn(() => Promise.resolve()),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
}))

async function settle(): Promise<void> {
  for (let i = 0; i < 6; i++) {
    await tick()
    await Promise.resolve()
  }
}

describe('TagEditToast', () => {
  let target: HTMLElement
  let component: ReturnType<typeof mount> | null = null

  beforeEach(() => {
    rollbackOperation.mockClear()
    clearAllToasts()
    target = document.createElement('div')
    document.body.appendChild(target)
  })

  afterEach(async () => {
    if (component) await unmount(component)
    component = null
    target.remove()
    clearAllToasts()
  })

  function mountToast(): HTMLButtonElement {
    component = mount(TagEditToast, {
      target,
      props: { toastId: 'tag-editor-applied', changed: 2, operationId: 'op-1' },
    })
    return target.querySelector('button') as HTMLButtonElement
  }

  it('says how many items changed and offers Undo', () => {
    const undo = mountToast()
    expect(target.querySelector('.message')?.textContent).toMatch(/2/)
    expect(undo).not.toBeNull()
  })

  it('rolls back the one journaled operation on Undo, then confirms with an info toast', async () => {
    const undo = mountToast()
    undo.click()
    await settle()
    expect(rollbackOperation).toHaveBeenCalledExactlyOnceWith('op-1', 'user')
    const toasts = getToasts()
    expect(toasts.some((t) => t.id === 'tag-editor-applied')).toBe(false)
    expect(toasts.filter((t) => typeof t.content === 'string' && t.level === 'info')).toHaveLength(1)
  })

  it('ignores a second click while the first Undo is running', async () => {
    const undo = mountToast()
    undo.click()
    undo.click()
    await settle()
    expect(rollbackOperation).toHaveBeenCalledTimes(1)
  })

  it('words a typed refusal as a warning toast', async () => {
    rollbackOperation.mockImplementationOnce(() =>
      Promise.reject(new RollbackRefusalFailure({ kind: 'alreadyRolledBack' })),
    )
    const undo = mountToast()
    undo.click()
    await settle()
    expect(getToasts().filter((t) => t.level === 'warn')).toHaveLength(1)
  })

  it('words an untyped failure as a warning toast too', async () => {
    rollbackOperation.mockImplementationOnce(() => Promise.reject(new Error('boom')))
    const undo = mountToast()
    undo.click()
    await settle()
    expect(getToasts().filter((t) => t.level === 'warn')).toHaveLength(1)
  })
})

describe('TagEditorHost', () => {
  let target: HTMLElement
  let component: ReturnType<typeof mount> | null = null
  let anchor: HTMLElement

  beforeEach(() => {
    clearAllToasts()
    target = document.createElement('div')
    document.body.appendChild(target)
    anchor = document.createElement('div')
    document.body.appendChild(anchor)
  })

  afterEach(async () => {
    if (component) await unmount(component)
    component = null
    target.remove()
    anchor.remove()
    clearAllToasts()
  })

  function mountHost(slots: { editor?: ReturnType<typeof editorOpening>; rename?: ReturnType<typeof renameOpening> }) {
    const callbacks = {
      onEditorClose: vi.fn(),
      onRename: vi.fn(),
      onRenameConfirm: vi.fn(),
      onRenameCancel: vi.fn(),
    }
    component = mount(TagEditorHost, {
      target,
      props: { editor: slots.editor ?? null, rename: slots.rename ?? null, ...callbacks },
    })
    return callbacks
  }

  const editorOpening = () => ({
    anchor,
    listingId: 'l1',
    paths: ['/a'],
    itemName: 'a',
    volumeId: 'root',
    folderPath: '/',
    sourcePaneSide: 'left' as const,
  })

  const renameOpening = () => ({
    tag: { name: 'Red', color: 6 },
    volumeId: 'root',
    folderPath: '/work',
    sourcePaneSide: 'left' as const,
  })

  function press(field: Element, key: string): void {
    field.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
  }

  it('renders nothing while both slots are empty', () => {
    mountHost({})
    expect(document.querySelector('[data-testid="tag-editor"]')).toBeNull()
    expect(document.querySelector('input')).toBeNull()
  })

  it('renders the popover for an editor opening and closes it through the callback on Escape', async () => {
    const { onEditorClose } = mountHost({ editor: editorOpening() })
    await settle()
    expect(document.querySelector('[data-testid="tag-editor"]')).not.toBeNull()
    press(document.querySelector('[role="combobox"]') as HTMLInputElement, 'Escape')
    await settle()
    expect(onEditorClose).toHaveBeenCalled()
  })

  it('raises the Undo toast once an apply changed something', async () => {
    mountHost({ editor: editorOpening() })
    await settle()
    const field = document.querySelector('[role="combobox"]') as HTMLInputElement
    press(field, ' ')
    await tick()
    press(field, 'Enter')
    await settle()
    const toast = getToasts().find((t) => t.id === 'tag-editor-applied')
    expect(toast?.props).toEqual({ changed: 2, operationId: 'op-9' })
    expect(toast?.timeoutMs).toBe(8000)
  })

  it('renders the rename dialog, and not the popover, for a rename opening', async () => {
    mountHost({ rename: renameOpening() })
    await settle()
    expect(document.querySelector('[data-testid="tag-editor"]')).toBeNull()
    expect(document.body.textContent).toContain('Red')
    expect(document.querySelector('input')).not.toBeNull()
  })
})

/** The real slots clear their opening inside `onClose`, and the popover's `anchor` is read from it. */
describe('Escape with the real slots', () => {
  let target: HTMLElement
  let anchor: HTMLElement
  let component: ReturnType<typeof mount> | null = null
  const uncaught = vi.fn((event: ErrorEvent) => {
    event.preventDefault()
  })

  beforeEach(() => {
    uncaught.mockClear()
    window.addEventListener('error', uncaught)
    target = document.createElement('div')
    anchor = document.createElement('div')
    document.body.append(target, anchor)
  })

  afterEach(async () => {
    window.removeEventListener('error', uncaught)
    if (component) await unmount(component)
    component = null
    target.remove()
    anchor.remove()
  })

  async function pressEscape(): Promise<void> {
    await settle()
    const popover = document.querySelector('.ui-popover')
    expect(popover).not.toBeNull()
    popover?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await settle()
  }

  it('closes the tag editor without throwing', async () => {
    const onRefocus = vi.fn()
    const slots = createTagEditorSlots({ onRefocus, startBirthOperation: () => 'started' })
    slots.showEditor({
      anchor,
      listingId: 'l1',
      paths: ['/a'],
      itemName: 'a',
      volumeId: 'root',
      folderPath: '/',
      sourcePaneSide: 'left',
    })
    component = mount(TagEditorHost, {
      target,
      props: {
        get editor() {
          return slots.editor
        },
        get rename() {
          return slots.rename
        },
        onEditorClose: () => {
          slots.closeEditor()
        },
        onRename: (tag: TagRenameOpening['tag']) => {
          slots.showRename(tag)
        },
        onRenameConfirm: vi.fn(),
        onRenameCancel: vi.fn(),
      },
    })
    await pressEscape()
    expect(uncaught).not.toHaveBeenCalled()
    expect(onRefocus).toHaveBeenCalledOnce()
    expect(document.querySelector('.ui-popover')).toBeNull()
  })

  it('closes the tag filter without throwing', async () => {
    const onRefocus = vi.fn()
    const slot = createTagFilterSlot({ onRefocus })
    slot.show({
      anchor,
      listingId: 'l1',
      folderName: 'Work',
      filter: { rows: [], isOpenOn: () => true, setPopoverOpen: vi.fn(), toggle: vi.fn() },
    } as unknown as TagFilterOpening)
    component = mount(TagFilterHost, {
      target,
      props: {
        get opening() {
          return slot.opening
        },
        onClose: slot.closeAndRefocus,
        onEditTags: vi.fn(),
      },
    })
    await pressEscape()
    expect(uncaught).not.toHaveBeenCalled()
    expect(onRefocus).toHaveBeenCalledOnce()
    expect(document.querySelector('.ui-popover')).toBeNull()
  })
})
