/**
 * `DeleteDialog.svelte`: the Enter or F2 typed while F8 waited for its rows, handed over as `queuedKey`
 * (`pane/file-operations/pending-press-keys.ts`), and what a confirm sends when Shift moves while
 * it waits. ❗ An unseen dialog confirms a trash only, never what nothing undoes.
 */

import { summarizeDeleteItems } from './delete-dialog-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { mount, tick } from 'svelte'
import type { OperationSnapshot } from '#lib/ipc/bindings.js'
import type { DeleteConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import { startScanPreview } from '#lib/tauri-commands/index.js'
import DeleteDialog from './DeleteDialog.svelte'
import { pinMintedIds, unpinMintedIds } from '../test-minted-ids'

// The dialog mints its own preview id; the scan events these tests emit name it.
beforeEach(() => {
  pinMintedIds('preview-1')
})
afterEach(() => {
  unpinMintedIds()
})

const { scanProgress, queueRows } = vi.hoisted(() => ({
  scanProgress: { emit: null as ((event: Record<string, unknown>) => void) | null },
  queueRows: { rows: [] as { snapshot: OperationSnapshot }[] },
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  startScanPreview: vi.fn(() => Promise.resolve({ previewId: 'preview-1' })),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  onScanPreviewProgress: vi.fn((cb: (event: Record<string, unknown>) => void) => {
    scanProgress.emit = cb
    return Promise.resolve(() => {})
  }),
  onScanPreviewComplete: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewError: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewCancelled: vi.fn(() => Promise.resolve(() => {})),
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn((id: string) => (id === 'fileOperations.runInBackground' ? false : 500)),
}))

vi.mock('#lib/settings/reactive-settings.svelte.js', () => ({
  formatFileSize: vi.fn((n: number | undefined) => (n === undefined ? '' : `${String(n)} B`)),
  getFileSizeFormat: vi.fn(() => 'binary'),
  getFileSizeUnit: vi.fn(() => 'bytes'),
}))

vi.mock('#lib/file-operations/queue/main-window-operations.svelte.js', () => ({
  getMainWindowOperationRows: () => queueRows.rows,
}))

const ITEMS = [{ name: 'notes.txt', isDirectory: false, isSymlink: false, size: 12 }]

interface DialogOptions {
  isPermanent?: boolean
  supportsTrash?: boolean
  isArchive?: boolean
  cloudOnlineOnly?: 'all' | 'mixed' | null
  cloudFolderMayHoldOnlineOnly?: boolean
  queuedKey?: 'Enter' | 'F2'
}

interface MountedDialog {
  target: HTMLElement
  component: ReturnType<typeof mount>
  confirms: boolean[]
  backgrounds: (string | null)[]
  press: () => DeleteConfirmer
}

function mountDialog(options: DialogOptions = {}): MountedDialog {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const confirms: boolean[] = []
  const backgrounds: (string | null)[] = []
  let confirmer: DeleteConfirmer | null = null
  const component = mount(DeleteDialog, {
    target,
    props: {
      items: summarizeDeleteItems(ITEMS),
      sourcePaths: ['/Users/test/notes.txt'],
      sourceFolderPath: '/Users/test',
      isPermanent: options.isPermanent ?? false,
      supportsTrash: options.supportsTrash ?? true,
      isArchive: options.isArchive ?? false,
      cloudOnlineOnly: options.cloudOnlineOnly ?? null,
      cloudFolderMayHoldOnlineOnly: options.cloudFolderMayHoldOnlineOnly ?? false,
      isFromCursor: true,
      queuedKey: options.queuedKey,
      sourceVolumeId: 'root',
      onConfirm: (_previewId: string | null, isPermanent: boolean) => confirms.push(isPermanent),
      onConfirmInBackground: (previewId: string | null) => backgrounds.push(previewId),
      registerConfirmer: (confirm: DeleteConfirmer) => {
        confirmer = confirm
        return () => {}
      },
      onCancel: () => {},
    },
  })
  return {
    target,
    component,
    confirms,
    backgrounds,
    press: () => {
      if (!confirmer) throw new Error('the dialog registered no confirmer')
      return confirmer
    },
  }
}

function overlayOf(target: HTMLElement): HTMLElement {
  const overlay = target.querySelector<HTMLElement>('[role="dialog"], [role="alertdialog"]')
  if (!overlay) throw new Error('dialog overlay not found')
  return overlay
}

function typeKey(target: HTMLElement, init: KeyboardEventInit & { type?: 'keydown' | 'keyup' }): void {
  const overlay = overlayOf(target)
  const active = document.activeElement
  const from = active instanceof HTMLElement && overlay.contains(active) ? active : overlay
  from.dispatchEvent(new KeyboardEvent(init.type ?? 'keydown', { bubbles: true, ...init }))
}

const settled = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 20))

/** Holds the scan's start, which every confirm awaits, until the returned call. */
function heldScanStart(): () => void {
  let start: (value: { previewId: string }) => void = () => {}
  vi.mocked(startScanPreview).mockReturnValueOnce(
    new Promise((resolve) => {
      start = resolve
    }),
  )
  return () => {
    start({ previewId: 'preview-1' })
  }
}

describe('a queued key', () => {
  it('confirms a trash, once, on Enter', async () => {
    const { confirms, backgrounds } = mountDialog({ queuedKey: 'Enter' })
    await settled()
    expect(confirms).toEqual([false])
    expect(backgrounds).toEqual([])
  })

  it('trashes in the background, once, on F2', async () => {
    const { confirms, backgrounds } = mountDialog({ queuedKey: 'F2' })
    await settled()
    expect(confirms).toEqual([])
    expect(backgrounds).toEqual(['preview-1'])
  })

  describe.each(['Enter', 'F2'] as const)('%s', (queuedKey) => {
    it.each([
      ['⇧F8', { isPermanent: true }],
      ['a volume with no trash', { supportsTrash: false }],
      ['an archive', { isPermanent: true, isArchive: true, supportsTrash: false }],
      ['online-only content', { cloudOnlineOnly: 'all' }],
    ] satisfies [string, DialogOptions][])(
      'leaves a permanent delete waiting for a real answer: %s',
      async (_what, options) => {
        const { confirms, backgrounds, target } = mountDialog({ ...options, queuedKey })
        await settled()
        expect(confirms).toEqual([])
        expect(backgrounds).toEqual([])
        expect(target.querySelector('[role="alertdialog"]')).not.toBeNull()
      },
    )
  })
})

describe('a confirm keeps the mode it was pressed in', () => {
  it('trashes when Shift goes down while it waits', async () => {
    const start = heldScanStart()
    const { confirms, target } = mountDialog()
    await tick()
    typeKey(target, { key: 'Enter' })
    await tick()
    typeKey(target, { key: 'Shift', shiftKey: true })
    await tick()
    start()
    await settled()
    expect(confirms).toEqual([false])
  })
})
