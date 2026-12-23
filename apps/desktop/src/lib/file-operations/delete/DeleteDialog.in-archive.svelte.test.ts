/**
 * `DeleteDialog.svelte` opened by Cmdr itself, after "Move into the archive" where there's no
 * trash. That can be minutes after the compress, so it says where the items are now, and never
 * calls them selected.
 */

import { summarizeDeleteItems } from './delete-dialog-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import DeleteDialog from './DeleteDialog.svelte'

vi.mock('#lib/tauri-commands/index.js', () => ({
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  checkHiddenLinks: vi.fn(() => Promise.resolve(null)),
  startScanPreview: vi.fn(() => Promise.resolve({ previewId: 'preview-1' })),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  onScanPreviewProgress: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewComplete: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewError: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewCancelled: vi.fn(() => Promise.resolve(() => {})),
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn(() => 500),
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: vi.fn((n: number | undefined) => (n === undefined ? '' : `${String(n)} B`)),
  getFileSizeFormat: vi.fn(() => 'binary'),
  getFileSizeUnit: vi.fn(() => 'bytes'),
}))

const FILE = { name: 'notes.txt', isDirectory: false, isSymlink: false, size: 12 }
const FOLDER = { name: 'photos', isDirectory: true, isSymlink: false }

async function openDialog(items: (typeof FILE | typeof FOLDER)[], archiveName?: string) {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(DeleteDialog, {
    target,
    props: {
      items: summarizeDeleteItems(items),
      sourcePaths: items.map((item) => `/Volumes/stick/${item.name}`),
      sourceFolderPath: '/Volumes/stick',
      isPermanent: true,
      supportsTrash: false,
      isFromCursor: false,
      sourceVolumeId: 'stick',
      archiveName,
      onConfirm: () => {},
      onCancel: () => {},
    },
  })
  await tick()
  const text = (selector: string) => target.querySelector(selector)?.textContent.replace(/\s+/g, ' ').trim()
  const described = target.querySelector('[role="alertdialog"]')?.getAttribute('aria-describedby') ?? ''
  return { title: text('#delete-dialog-title'), line: text('#delete-in-archive-text'), described }
}

describe('DeleteDialog for the originals of an archive', () => {
  beforeEach(() => {
    document.body.innerHTML = ''
  })

  it('says which archive holds them, and calls nothing selected', async () => {
    const dialog = await openDialog([FILE, FOLDER], 'qa1.zip')
    expect(dialog.title).toBe('Delete 1 file and 1 folder')
    expect(dialog.line).toBe('They’re in “qa1.zip” now.')
    expect(dialog.described).toBe('delete-in-archive-text delete-warning-text')
  })

  it('speaks of a single item as one', async () => {
    const dialog = await openDialog([FOLDER], 'qa1.zip')
    expect(dialog.line).toBe('It’s in “qa1.zip” now.')
  })

  it('leaves an ordinary delete as it was', async () => {
    const dialog = await openDialog([FILE, FOLDER])
    expect(dialog.title).toBe('Delete 1 selected file and 1 folder')
    expect(dialog.line).toBeUndefined()
    expect(dialog.described).toBe('delete-warning-text')
  })
})
