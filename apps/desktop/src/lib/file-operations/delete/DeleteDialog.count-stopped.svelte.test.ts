/**
 * `DeleteDialog.svelte`: a count that stopped says so (#1358).
 *
 * Regression anchor: on a Windows `subst` drive and on `\\localhost\C$`, the scan summary read
 * "0 bytes / 0 files" with nothing saying the walk never ran, which reads as "nothing to delete".
 */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import DeleteDialog from './DeleteDialog.svelte'
import * as commands from '#lib/tauri-commands/index.js'
import type { ScanPreviewErrorEvent, ScanPreviewProgressEvent } from '#lib/ipc/bindings.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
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

let mounted: ReturnType<typeof mount> | null = null

async function mountDialog(): Promise<HTMLElement> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mounted = mount(DeleteDialog, {
    target,
    props: {
      sourceItems: [{ name: 'photos', isDirectory: true, isSymlink: false }],
      sourcePaths: ['X:/photos'],
      sourceFolderPath: 'X:/',
      isPermanent: false,
      supportsTrash: true,
      isFromCursor: true,
      sourceVolumeId: 'path-x',
      onConfirm: vi.fn(),
      onCancel: vi.fn(),
    },
  })
  for (let i = 0; i < 10; i++) await tick()
  return target
}

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  document.body.innerHTML = ''
  vi.mocked(commands.startScanPreview).mockResolvedValue({ previewId: 'preview-1' })
})

describe('DeleteDialog when the count stops', () => {
  it('says the size is unknown, in place of zeros, when nothing could be counted', async () => {
    vi.mocked(commands.startScanPreview).mockResolvedValue({
      refusal: { type: 'source_not_connected', volumeId: 'path-x' },
    })
    const target = await mountDialog()

    expect(target.querySelector('[data-test="delete-count-stopped"]')?.textContent).toContain(
      'Couldn’t count these items',
    )
    expect(target.querySelector('.scan-stats')).toBeNull()
  })

  it('keeps a partial tally and says there may be more', async () => {
    let onProgress: (event: ScanPreviewProgressEvent) => void = () => {}
    let onError: (event: ScanPreviewErrorEvent) => void = () => {}
    vi.mocked(commands.onScanPreviewProgress).mockImplementationOnce((handler) => {
      onProgress = handler
      return Promise.resolve(() => {})
    })
    vi.mocked(commands.onScanPreviewError).mockImplementationOnce((handler) => {
      onError = handler
      return Promise.resolve(() => {})
    })
    const target = await mountDialog()

    onProgress({ previewId: 'preview-1', filesFound: 4, dirsFound: 1, bytesFound: 40 } as ScanPreviewProgressEvent)
    onError({ previewId: 'preview-1', message: 'x', timedOut: true } as ScanPreviewErrorEvent)
    await tick()

    expect(target.querySelector('.scan-stats')).not.toBeNull()
    expect(target.querySelector('[data-test="delete-count-stopped"]')?.textContent).toContain(
      'there may be more than this',
    )
  })
})
