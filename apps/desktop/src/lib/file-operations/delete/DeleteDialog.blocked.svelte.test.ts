/**
 * `DeleteDialog.svelte` over items a permanent delete would leave half gone, since folders in them take
 * no changes from us (`delete/unwritable_folders.rs`), and over items already in the trash.
 *
 * Regression anchor: the delete ran into such a folder partway, after every file before it was gone.
 */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, tick, unmount } from 'svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import { summarizeDeleteItems } from './delete-dialog-utils'
import type { BlockedDeleteSource } from '#lib/ipc/bindings.js'

const h = vi.hoisted(() => ({
  complete: undefined as ((event: Record<string, unknown>) => void) | undefined,
  showInFinder: vi.fn(() => Promise.resolve(null)),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  checkHiddenLinks: vi.fn(() => Promise.resolve(null)),
  startScanPreview: vi.fn((previewId: string) => Promise.resolve({ previewId })),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  onScanPreviewProgress: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewComplete: vi.fn((listener: (event: Record<string, unknown>) => void) => {
    h.complete = listener
    return Promise.resolve(() => {})
  }),
  onScanPreviewError: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewCancelled: vi.fn(() => Promise.resolve(() => {})),
  showInFinder: h.showInFinder,
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn(() => 500),
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: vi.fn((n: number | undefined) => (n === undefined ? '' : `${String(n)} B`)),
  getFileSizeFormat: vi.fn(() => 'binary'),
  getFileSizeUnit: vi.fn(() => 'bytes'),
}))

import DeleteDialog from './DeleteDialog.svelte'
import { cancelScanPreview, startScanPreview } from '#lib/tauri-commands/index.js'

let mounted: ReturnType<typeof mount> | null = null

async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) await tick()
  flushSync()
}

interface Opened {
  target: HTMLElement
  onConfirm: ReturnType<typeof vi.fn>
  onDeleteOthers: ReturnType<typeof vi.fn>
  onCancel: ReturnType<typeof vi.fn>
}

/** Opens the dialog over `sourcePaths`, and finishes its walk with `blockedSources`. */
async function open(
  sourcePaths: string[],
  blockedSources: BlockedDeleteSource[],
  props: { isPermanent?: boolean; supportsTrash?: boolean; alreadyInTrash?: boolean } = {},
): Promise<Opened> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const callbacks = { onConfirm: vi.fn(), onDeleteOthers: vi.fn(), onCancel: vi.fn() }
  mounted = mount(DeleteDialog, {
    target,
    props: {
      items: summarizeDeleteItems(
        sourcePaths.map((path) => ({ name: path.split('/').pop() ?? path, isDirectory: true, isSymlink: false })),
      ),
      sourcePaths,
      sourceFolderPath: '/work',
      isPermanent: true,
      supportsTrash: true,
      isFromCursor: false,
      sourceVolumeId: 'root',
      ...callbacks,
      ...props,
    },
  })
  await settle()
  h.complete?.({ previewId: walkId(), filesTotal: 3, dirsTotal: 3, bytesTotal: 3, dedupBytesTotal: 3, blockedSources })
  await settle()
  return { target, ...callbacks }
}

/** The id of the dialog's own walk. */
const walkId = () => vi.mocked(startScanPreview).mock.lastCall?.[0]

function footerButtons(target: HTMLElement): string[] {
  const labels = [...target.querySelectorAll('button')].map((b) => b.textContent.trim())
  return labels.filter((label) => label !== '' && label !== '×')
}

function press(target: HTMLElement, label: string): void {
  const button = [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === label)
  if (!button) throw new Error(`no "${label}" in ${footerButtons(target).join(', ')}`)
  button.click()
}

function pressEnter(target: HTMLElement): void {
  target
    .querySelector('[data-dialog-id="delete-confirmation"]')
    ?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))
}

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
  vi.clearAllMocks()
})

describe('DeleteDialog over items it can’t delete whole', () => {
  it('says why for one item, shows it in the file manager, and offers no Delete', async () => {
    const { target, onConfirm, onCancel } = await open(
      ['/work/app'],
      [{ path: '/work/app', block: 'ownedByAnotherUser', lock: null }],
    )

    expect(target.textContent).toContain('Can’t delete “app”')
    expect(target.querySelector('[data-test="delete-blocked"]')?.textContent).toContain('belongs to another user')
    expect(footerButtons(target).some((label) => label.startsWith('Delete'))).toBe(false)

    press(target, tString('commands.fileShowInFileManager.label'))
    expect(h.showInFinder).toHaveBeenCalledExactlyOnceWith('/work/app')

    pressEnter(target)
    await settle()
    expect(onConfirm).not.toHaveBeenCalled()
    expect(onCancel).toHaveBeenCalledOnce()
  })

  it('deletes only the others of a mixed selection', async () => {
    const { target, onConfirm, onDeleteOthers } = await open(
      ['/work/a', '/work/app/', '/work/b', '/work/closed', '/work/c'],
      [
        { path: '/work/app', block: 'ownedByAnotherUser', lock: null },
        { path: '/work/closed', block: 'readOnly', lock: null },
      ],
    )

    expect(target.textContent).toContain('Can’t delete 2 of 5 items')
    press(target, 'Delete the other 3')
    expect(onDeleteOthers).toHaveBeenCalledExactlyOnceWith(['/work/a', '/work/b', '/work/c'], walkId())
    expect(onConfirm).not.toHaveBeenCalled()
  })

  // "Can’t delete 1 of 2 items" alone left the person to find out which one.
  it('names the items it can’t delete, the first three of many', async () => {
    const one = await open(['/work/a', '/work/app'], [{ path: '/work/app', block: 'readOnly', lock: null }])
    expect(one.target.querySelector('[data-test="delete-blocked"]')?.textContent).toContain(
      '1 item is read-only, or holds a folder that is: app.',
    )
    if (mounted) await unmount(mounted)

    const paths = ['a', 'b', 'c', 'd', 'e'].map((name) => `/work/${name}`)
    const many = await open(
      ['/work/free', ...paths],
      paths.map((path) => ({ path, block: 'readOnly' as const, lock: null })),
    )
    expect(many.target.querySelector('[data-test="delete-blocked"]')?.textContent).toContain('a, b, c, and 2 more')
  })

  // It named the first locked file of eight, once the delete had started, and offered no way on.
  it('names the locked items, and deletes exactly the others', async () => {
    const locked = ['1', '2', '3', '4'].map((n) => `/work/locked ${n}.txt`)
    const { target, onConfirm, onDeleteOthers } = await open(
      ['/work/a', locked[0], '/work/folder', locked[1], locked[2], '/work/b', locked[3]],
      [
        { path: locked[0], block: 'locked', lock: locked[0] },
        { path: '/work/folder', block: 'locked', lock: '/work/folder/in/deep.txt' },
        ...locked.slice(1).map((path) => ({ path, block: 'locked' as const, lock: path })),
      ],
    )

    expect(target.textContent).toContain('Can’t delete 5 of 7 items')
    const text = target.querySelector('[data-test="delete-blocked"]')?.textContent
    expect(text).toContain(
      '5 items are locked, or hold something that is: locked 1.txt, folder, locked 2.txt, and 2 more.',
    )
    expect(text).toContain('then try again.')
    press(target, tString('commands.fileShowInFileManager.label'))
    expect(h.showInFinder).toHaveBeenCalledExactlyOnceWith(locked[0])
    press(target, 'Delete the other 2')
    expect(onDeleteOthers).toHaveBeenCalledExactlyOnceWith(['/work/a', '/work/b'], walkId())
    expect(cancelScanPreview).not.toHaveBeenCalled()
    expect(onConfirm).not.toHaveBeenCalled()
  })

  // One letter off, and the locked one would go as one of "the others".
  it('tells look-alike names apart', async () => {
    const [composed, decomposed] = ['/work/r\u00e9sum\u00e9', '/work/re\u0301sume\u0301']
    const others = [decomposed, '/work/Notes', '/work/notes ', '/work/notes/inside', '/work/notes.txt']
    const { target, onDeleteOthers } = await open(
      [composed, ...others, '/work/notes'],
      [composed, '/work/notes'].map((path) => ({ path, block: 'locked' as const, lock: path })),
    )

    press(target, 'Delete the other 5')
    expect(onDeleteOthers).toHaveBeenCalledExactlyOnceWith(others, walkId())
  })

  it('says where the lock is for one item, which can hold it deep inside', async () => {
    const lock = '/work/app/in/<deep>.txt'
    const { target, onCancel, onConfirm, onDeleteOthers } = await open(
      ['/work/app'],
      [{ path: '/work/app', block: 'locked', lock }],
    )

    expect(target.textContent).toContain('Can’t delete “<deep>.txt”')
    expect(target.querySelector('[data-test="delete-blocked"]')?.textContent).toContain(`${lock} is locked.`)
    press(target, tString('commands.fileShowInFileManager.label'))
    expect(h.showInFinder).toHaveBeenCalledExactlyOnceWith(lock)
    pressEnter(target)
    await settle()
    expect(onCancel).toHaveBeenCalledOnce()
    expect(onConfirm).not.toHaveBeenCalled()
    expect(onDeleteOthers).not.toHaveBeenCalled()
  })

  // Deleting "the others" of a selection that doesn't name the blocked item would delete that one too.
  it('offers no others when a blocked item isn’t among the selected paths', async () => {
    const { target } = await open(['/work/a', '/work/b'], [{ path: '/private/work/b', block: 'readOnly', lock: null }])

    expect(target.querySelector('[data-test="delete-blocked"]')).not.toBeNull()
    expect(footerButtons(target).some((label) => label.startsWith('Delete'))).toBe(false)
  })

  it('leaves the trash alone, which takes such a folder along', async () => {
    const { target, onConfirm } = await open(['/work/app'], [{ path: '/work/app', block: 'readOnly', lock: null }], {
      isPermanent: false,
    })

    expect(target.querySelector('[data-test="delete-blocked"]')).toBeNull()
    press(target, 'Move to trash')
    await settle()
    expect(onConfirm).toHaveBeenCalledOnce()
    expect(onConfirm.mock.calls[0][1]).toBe(false)
  })
})

describe('DeleteDialog over items already in the trash', () => {
  it('says so, and deletes for good', async () => {
    const { target, onConfirm } = await open(['/Users/test_user_1/.Trash/a', '/Users/test_user_1/.Trash/b'], [], {
      supportsTrash: false,
      alreadyInTrash: true,
    })

    expect(target.querySelector('#delete-warning-text')?.textContent).toContain('These items are already in the trash.')
    expect(target.querySelector('[role="switch"]')).toBeNull()
    press(target, tString('fileOperations.delete.confirmDelete'))
    await settle()
    expect(onConfirm.mock.calls[0][1]).toBe(true)
  })
})
