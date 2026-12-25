/**
 * `DeleteDialog.svelte` over a mounted share, where a link to a folder looks like a folder.
 *
 * With the person's switch off, the dialog refuses and offers to turn the direct connection on;
 * where nobody can tell for another reason, it warns, and the person's Delete says they read it.
 * An agent's press never says so.
 */

import { summarizeDeleteItems } from './delete-dialog-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import DeleteDialog from './DeleteDialog.svelte'
import * as commands from '#lib/tauri-commands/index.js'
import type { LinkDoubt } from '#lib/ipc/bindings.js'
import type { HiddenLinksDoubt } from './delete-scan-state.svelte'
import type { DeleteConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'

vi.mock('#lib/tauri-commands/index.js', () => ({
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  checkHiddenLinks: vi.fn(() => Promise.resolve(null)),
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

const doubt = (why: LinkDoubt): HiddenLinksDoubt => ({
  type: 'folders_may_be_links',
  path: '/mnt/share/album',
  volumeId: 'smb-1',
  share: 'share',
  why,
})

const onConfirm = vi.fn()
const onConnectDirectly = vi.fn()

async function mountDialog(
  options: { isDirectory?: boolean; supportsTrash?: boolean } = {},
): Promise<{ target: HTMLElement; press: DeleteConfirmer }> {
  const target = document.createElement('div')
  document.body.appendChild(target)
  // A holder: TS can't see the dialog's own call set a plain `let`.
  const registered: { press?: DeleteConfirmer } = {}
  mounted = mount(DeleteDialog, {
    target,
    props: {
      items: summarizeDeleteItems([{ name: 'album', isDirectory: options.isDirectory ?? true, isSymlink: false }]),
      sourcePaths: ['/mnt/share/album'],
      sourceFolderPath: '/mnt/share',
      isPermanent: true,
      supportsTrash: options.supportsTrash ?? false,
      isFromCursor: true,
      sourceVolumeId: 'smb-1',
      onConfirm,
      onCancel: vi.fn(),
      onConnectDirectly,
      registerConfirmer: (own: DeleteConfirmer) => {
        registered.press = own
        return () => {}
      },
    },
  })
  // Let the scan start's awaits and the share's answer settle.
  for (let i = 0; i < 12; i++) await tick()
  if (registered.press === undefined) throw new Error('the dialog registers its own confirm')
  return { target, press: registered.press }
}

function button(target: HTMLElement, label: string): HTMLButtonElement | undefined {
  return [...target.querySelectorAll('button')].find((b) => b.textContent.trim() === label)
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
  vi.mocked(commands.checkHiddenLinks).mockResolvedValue(null)
})

describe('DeleteDialog over a share that shows links as folders', () => {
  it.each(['switchedOffForShare', 'switchedOffForAll'] as const)(
    'refuses while the direct connection is off, and offers to turn it on (%s)',
    async (why) => {
      vi.mocked(commands.checkHiddenLinks).mockResolvedValue(doubt(why))
      const { target } = await mountDialog()

      const refusal = target.querySelector('[data-test="delete-hidden-links-refusal"]')
      expect(refusal?.textContent).toContain('Folders here may be links to other folders')
      expect(button(target, 'Delete')).toBeUndefined()
      expect(onConnectDirectly).not.toHaveBeenCalled()

      button(target, 'Turn on direct connection')?.click()
      expect(onConnectDirectly).toHaveBeenCalledWith(doubt(why))
    },
  )

  it('takes Enter as its default button while it refuses, and never as a Delete', async () => {
    vi.mocked(commands.checkHiddenLinks).mockResolvedValue(doubt('switchedOffForShare'))
    const { target } = await mountDialog()
    pressEnter(target)
    for (let i = 0; i < 5; i++) await tick()
    expect(onConfirm).not.toHaveBeenCalled()
    expect(onConnectDirectly).toHaveBeenCalledExactlyOnceWith(doubt('switchedOffForShare'))
  })

  it('warns where nobody can tell, and a Delete then says the person read it', async () => {
    vi.mocked(commands.checkHiddenLinks).mockResolvedValue(doubt('serverTooOld'))
    const { target } = await mountDialog()

    const warning = target.querySelector('[data-test="delete-hidden-links-warning"]')
    expect(warning?.textContent).toContain('its server is too old to tell them apart')
    const described = target.querySelector('[data-dialog-id="delete-confirmation"]')?.getAttribute('aria-describedby')
    expect(described).toContain('delete-hidden-links-text')
    expect(button(target, 'Connect directly')).toBeUndefined()

    button(target, 'Delete')?.click()
    await vi.waitFor(() => {
      expect(onConfirm).toHaveBeenCalledOnce()
    })
    expect(JSON.stringify(onConfirm.mock.calls[0])).toContain('"acceptHiddenLinks":true')
  })

  it('accepts nothing for a warning that came up after the press', async () => {
    // Both answers are still out when the person presses Delete.
    let scanStarts: (started: { previewId: string }) => void = () => {}
    let shareAnswers: (answer: HiddenLinksDoubt) => void = () => {}
    vi.mocked(commands.startScanPreview).mockReturnValueOnce(
      new Promise((resolve) => {
        scanStarts = resolve
      }),
    )
    vi.mocked(commands.checkHiddenLinks).mockReturnValueOnce(
      new Promise((resolve) => {
        shareAnswers = resolve
      }),
    )
    const { target } = await mountDialog()
    button(target, 'Delete')?.click()
    await tick()

    shareAnswers(doubt('serverTooOld'))
    await vi.waitFor(() => {
      expect(target.querySelector('[data-test="delete-hidden-links-warning"]')).not.toBeNull()
    })
    scanStarts({ previewId: 'preview-1' })
    await vi.waitFor(() => {
      expect(onConfirm).toHaveBeenCalledOnce()
    })
    // The start then refuses, and asks for real.
    expect(JSON.stringify(onConfirm.mock.calls[0])).not.toContain('acceptHiddenLinks')
  })

  it.each(['switchedOffForShare', 'serverTooOld'] as const)(
    'lets an agent’s press reach the start, whose refusal answers it, and accepts nothing for it (%s)',
    async (why) => {
      vi.mocked(commands.checkHiddenLinks).mockResolvedValue(doubt(why))
      const { press } = await mountDialog()
      await press({ mcpRequestId: 'req-1' })
      expect(onConfirm).toHaveBeenCalledOnce()
      expect(onConfirm.mock.lastCall?.[2]).toEqual({ mcpRequestId: 'req-1' })
    },
  )

  it('offers a sign-in where the server wants one', async () => {
    vi.mocked(commands.checkHiddenLinks).mockResolvedValue(doubt('signInNeeded'))
    const { target } = await mountDialog()
    button(target, 'Connect directly')?.click()
    expect(onConnectDirectly).toHaveBeenCalledWith(doubt('signInNeeded'))
  })

  it('accepts nothing where Cmdr had no doubt', async () => {
    const { target } = await mountDialog()
    expect(target.querySelector('[data-test="delete-hidden-links-warning"]')).toBeNull()
    button(target, 'Delete')?.click()
    await vi.waitFor(() => {
      expect(onConfirm).toHaveBeenCalledOnce()
    })
    expect(JSON.stringify(onConfirm.mock.calls[0])).not.toContain('acceptHiddenLinks')
  })

  it('asks no server about a selection without a folder, nor where there is a trash', async () => {
    await mountDialog({ isDirectory: false })
    if (mounted) void unmount(mounted)
    await mountDialog({ supportsTrash: true })
    expect(commands.checkHiddenLinks).not.toHaveBeenCalled()
  })
})
