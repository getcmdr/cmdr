/**
 * `TransferDialog`'s "skip system clutter files" toggle (#314), through the component: it
 * starts from `fileOperations.osJunkFiles`, its link names that default (or offers to stop
 * asking) and opens the setting row, a flip is a one-off that the confirm carries and the
 * preview walks again for, and rename mode shows none. The policy mapping itself is
 * unit-tested in `os-junk-files.test.ts`; which names match is the backend's.
 */

import { describe, it, expect, vi, beforeEach, onTestFinished, afterEach } from 'vitest'
import { mount, tick } from 'svelte'
import TransferDialog from './TransferDialog.svelte'
import { withPlatform } from '#lib/platform/test-platform.js'
import type { TransferConfirmPayload } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
import * as commands from '#lib/tauri-commands/index.js'
import type { openSettingsWindow } from '#lib/settings/settings-window.js'
import { pinMintedIds, unpinMintedIds } from '../test-minted-ids'

// The dialog mints its own preview id; the scan events these tests emit name it.
beforeEach(() => {
  pinMintedIds('preview-1')
})
afterEach(() => {
  unpinMintedIds()
})

const settingsState: { osJunk: unknown } = { osJunk: 'ask' }
const setSettingMock = vi.fn<(id: string, value: unknown) => void>()
const openSettingsWindowMock = vi.fn<(...args: Parameters<typeof openSettingsWindow>) => Promise<void>>(() =>
  Promise.resolve(),
)

vi.mock('#lib/tauri-commands/index.js', () => ({
  getHomeFolder: vi.fn(() => Promise.resolve('/Users/test')),
  // The destination's name rules never answer here: the dialog keeps POSIX's.
  getNameRules: vi.fn(() => new Promise(() => {})),
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  getVolumeSpace: vi.fn(() =>
    Promise.resolve({ data: { totalBytes: 1024 * 1024 * 1024, availableBytes: 1024 * 1024 * 500 } }),
  ),
  startScanPreview: vi.fn(() => Promise.resolve({ previewId: 'preview-1' })),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  checkScanPreviewStatus: vi.fn(() => Promise.resolve(null)),
  onScanPreviewProgress: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewComplete: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewError: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewCancelled: vi.fn(() => Promise.resolve(() => {})),
  cancelConflictCheck: vi.fn(() => Promise.resolve()),
  scanVolumeForConflicts: vi.fn(() => Promise.resolve([])),
  destinationExists: vi.fn(() => Promise.resolve({ data: true, timedOut: false })),
  destinationWriteAccess: vi.fn(() => Promise.resolve({ kind: 'unknown' })),
  destinationRootEcho: vi.fn(() => Promise.resolve(null)),
  localMoveIsRename: vi.fn(() => Promise.resolve(false)),
  DEFAULT_VOLUME_ID: 'root',
}))

vi.mock('#lib/settings/index.js', () => ({
  getSetting: (id: string) => (id === 'fileOperations.osJunkFiles' ? settingsState.osJunk : 500),
  setSetting: (id: string, value: unknown) => {
    setSettingMock(id, value)
  },
  getDefaultValue: vi.fn(() => 6),
  onSpecificSettingChange: vi.fn(() => () => {}),
  getSettingDefinition: vi.fn(() => ({
    label: 'Compression level',
    constraints: { min: 1, max: 9, step: 1, sliderStops: [1, 2, 3, 4, 5, 6, 7, 8, 9] },
  })),
}))

vi.mock('#lib/settings/settings-window.js', () => ({
  openSettingsWindow: (...args: Parameters<typeof openSettingsWindow>) => openSettingsWindowMock(...args),
  settingAnchorId: (id: string) => `setting-${id}`,
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () => [{ id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false }],
}))

const startScanPreviewMock = vi.mocked(commands.startScanPreview)

function mountDialog(
  opts: {
    newName?: string
    doubt?: commands.MoveDoubt
    onConfirm?: (payload: TransferConfirmPayload) => void
  } = {},
) {
  const target = document.createElement('div')
  document.body.appendChild(target)
  mount(TransferDialog, {
    target,
    props: {
      operationType: 'copy',
      sourcePaths: ['/Users/test/photos'],
      destinationPath: '/Users/test/dest',
      currentVolumeId: 'root',
      fileCount: 0,
      folderCount: 1,
      sourceFolderPath: '/Users/test',
      sourceVolumeId: 'root',
      destVolumeId: 'root',
      newName: opts.newName,
      doubt: opts.doubt,
      onConfirm: opts.onConfirm ?? (() => {}),
      onCancel: () => {},
    },
  })
  return target
}

async function flushMicrotasks(rounds = 8): Promise<void> {
  for (let i = 0; i < rounds; i++) {
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 0)
    })
    await tick()
  }
}

function toggle(target: HTMLElement): HTMLInputElement | null {
  return target.querySelector<HTMLInputElement>('.os-junk-row input[type="checkbox"]')
}

function link(target: HTMLElement): HTMLButtonElement | null {
  return target.querySelector<HTMLButtonElement>('.os-junk-row button')
}

function confirmButton(target: HTMLElement): HTMLButtonElement {
  const btn = target.querySelector<HTMLButtonElement>('.btn-primary')
  if (!btn) throw new Error('confirm button not rendered')
  return btn
}

/** The `osJunkFiles` argument of every `startScanPreview` call so far. */
function walkedWith(): unknown[] {
  return startScanPreviewMock.mock.calls.map((call) => call[5])
}

beforeEach(() => {
  settingsState.osJunk = 'ask'
  setSettingMock.mockReset()
  openSettingsWindowMock.mockClear()
  startScanPreviewMock.mockClear()
  document.body.innerHTML = ''
})

describe('the toggle starts from the setting', () => {
  it.each([
    ['ask', false, 'Don’t ask again'],
    ['include', false, 'Including by default'],
    ['skip', true, 'Skipping by default'],
  ] as const)('on %s it starts %s, and the link reads “%s”', async (policy, ticked, linkText) => {
    settingsState.osJunk = policy
    const target = mountDialog()
    await flushMicrotasks()
    expect(toggle(target)?.checked).toBe(ticked)
    expect(link(target)?.textContent.trim()).toBe(linkText)
    expect(walkedWith()).toEqual([ticked ? 'skip' : 'include'])
  })
})

describe('every OS skips the one merged set (#1416)', () => {
  it.each(['macos', 'windows', 'linux'] as const)('on %s the toggle names the same set', async (platform) => {
    onTestFinished(withPlatform(platform))
    const target = mountDialog()
    await flushMicrotasks()
    expect(target.querySelector('.os-junk-row label')?.textContent.trim()).toBe(
      'Skip system clutter files (.DS_Store, Thumbs.db, and more)',
    )
  })
})

describe('the toggle is a one-off override', () => {
  it('carries a flip to the confirm and walks the preview again for it, never touching the setting', async () => {
    settingsState.osJunk = 'include'
    let sent: TransferConfirmPayload | null = null
    const target = mountDialog({
      onConfirm: (payload) => {
        sent = payload
      },
    })
    await flushMicrotasks()
    toggle(target)?.click()
    await flushMicrotasks()
    expect(walkedWith()).toEqual(['include', 'skip'])

    confirmButton(target).click()
    await flushMicrotasks()
    expect(sent).toMatchObject({ osJunkFiles: 'skip' })
    expect(setSettingMock).not.toHaveBeenCalled()
  })
})

describe('the link', () => {
  it('opens Settings at the “skip system clutter files” row', async () => {
    const target = mountDialog()
    await flushMicrotasks()
    link(target)?.click()
    await flushMicrotasks()
    expect(openSettingsWindowMock).toHaveBeenCalledWith(
      'transfer-dialog',
      ['Behavior', 'Navigation & file ops'],
      'setting-fileOperations.osJunkFiles',
    )
  })
})

describe('a pasted move that asks why', () => {
  it('offers no “Don’t ask again”, which would read as about that question', async () => {
    const target = mountDialog({ doubt: 'earlierRun' })
    await flushMicrotasks()
    expect(toggle(target)).not.toBeNull()
    expect(link(target)).toBeNull()
  })

  it('still names a default the toggle started from', async () => {
    settingsState.osJunk = 'skip'
    const target = mountDialog({ doubt: 'earlierRun' })
    await flushMicrotasks()
    expect(link(target)?.textContent.trim()).toBe('Skipping by default')
  })
})

describe('rename mode', () => {
  it('shows no toggle and leaves nothing out, whatever the default', async () => {
    settingsState.osJunk = 'skip'
    let sent: TransferConfirmPayload | null = null
    const target = mountDialog({
      newName: 'renamed',
      onConfirm: (payload) => {
        sent = payload
      },
    })
    await flushMicrotasks()
    expect(toggle(target)).toBeNull()
    confirmButton(target).click()
    await flushMicrotasks()
    expect(sent).toMatchObject({ osJunkFiles: 'include' })
  })
})
