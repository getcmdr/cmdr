/** Shared IPC doubles and mount helpers for TransferDialog component tests. */
import { vi, expect, beforeEach, afterEach } from 'vitest'
import { mount, unmount, tick } from 'svelte'
import TransferDialog from './TransferDialog.svelte'
import { pinMintedIds, unpinMintedIds } from '../test-minted-ids'
import * as commands from '#lib/tauri-commands/index.js'
import type { ArchiveExamination } from '#lib/ipc/bindings.js'
import type { DialogOperation } from '../write-operation-types'
import type { ExtractableRows } from './extract-types'
import type { NameFilter, VolumeConflictInfo } from '#lib/tauri-commands/index.js'
import type { TransferConfirmPayload, TransferConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'

export const startScanPreviewMock = vi.mocked(commands.startScanPreview)
export const cancelScanPreviewMock = vi.mocked(commands.cancelScanPreview)
export const cancelConflictCheckMock = vi.mocked(commands.cancelConflictCheck)

/** The id the dialog mints for its preview in these tests (`../test-minted-ids.ts`). */
export const MINTED_ID = 'preview-1'
export const estimateOperationCostMock = vi.mocked(commands.estimateOperationCost)

// Captured scan-preview-complete callback, so a test can decide WHEN the
// (slow) byte scan finishes relative to the conflict check.
export let scanCompleteCb: ((e: ScanCompleteEvent) => void) | null = null

interface ScanCompleteEvent {
  previewId: string
  filesTotal: number
  dirsTotal: number
  bytesTotal: number
  dedupBytesTotal: number
  unknownLengthFiles?: number
  leftOutByFilter?: number
}

// `scanVolumeForConflicts`'s real signature (`mtp.ts`) is positional all the way down to
// the raw IPC binding, so the exposed mock (below, in the `#lib/tauri-commands` factory)
// stays positional too; this inner mock is what tests actually assert against, as a named
// payload so a future edit can't silently swap `volumeId` and `destPath`.
export const scanVolumeForConflictsMock = vi.fn<
  (payload: {
    volumeId: string
    sourceItems: unknown[]
    destPath: string
    sourceVolumeId?: string
    sourcePaths?: string[]
    onlyFiles?: NameFilter | null
  }) => Promise<VolumeConflictInfo[]>
>(() => Promise.resolve([]))

// Destination-existence probe (`destinationExists`, which counts a name the
// volume holds in another Unicode spelling) behind the "this folder will be
// created" warning.
// Defaults to "exists" so most tests see no warning; a test overrides it. Same
// positional-real-signature reasoning as `scanVolumeForConflictsMock` above.
export const destinationExistsMock = vi.fn<
  (payload: { path: string; volumeId?: string }) => Promise<{ data: boolean; timedOut: boolean }>
>(() => Promise.resolve({ data: true, timedOut: false }))

// What a look inside an archive finds (`examineArchive`). Defaults to one named folder's worth.
export const READY: ArchiveExamination = {
  kind: 'ready',
  folder: 'photos',
  hasOwnFolder: true,
  files: 12,
  bytes: 2048,
  leftOut: 0,
}
export const examineArchiveMock = vi.fn<
  (payload: { volumeId: string; archivePath: string }) => Promise<ArchiveExamination>
>(() => Promise.resolve(READY))

// The free archive name (`free_archive_path`). Defaults to "it's free".
export const freeArchivePathMock = vi.fn<(payload: { path: string; volumeId: string }) => Promise<string | null>>(
  (payload) => Promise.resolve(payload.path),
)

// Whether the destination folder takes writes, behind the red "nothing can go
// here" notice. Defaults to "can't tell" so most tests see no notice.
type WriteAccessAnswer =
  | { kind: 'writable' }
  | { kind: 'unwritable'; reason: 'readOnlyFilesystem' | 'noPermission' | 'unexplained' }
  | { kind: 'unknown' }
export const destinationWriteAccessMock = vi.fn<
  (payload: { volumeId: string; path: string }) => Promise<WriteAccessAnswer>
>(() => Promise.resolve({ kind: 'unknown' }))

// The backend's reading of the destination box (`edited_destination`). Defaults to what it
// answers whenever no escape is involved: the box's text itself.
export const editedDestinationMock = vi.fn<
  (payload: { prefill: string; edited: string; sourcePaths: string[] }) => Promise<string>
>((payload) => Promise.resolve(payload.edited))

// Both readings of a destination that repeats the place's own root folder (#164).
// Defaults to "reads one way" so most tests see no warning.
interface RootEchoAnswer {
  rootFolder: string
  resolved: string
  stripped: string
}
export const destinationRootEchoMock = vi.fn<
  (payload: { volumeId: string; path: string }) => Promise<RootEchoAnswer | null>
>(() => Promise.resolve(null))

// Whether a move within the local disk renames in place (`localMoveIsRename`, #1949).
// Defaults to "no" so a root-to-root move scans, as most tests expect; a test overrides it.
export const localMoveIsRenameMock = vi.fn<
  (payload: { sourceFolders: string[]; destination: string }) => Promise<boolean>
>(() => Promise.resolve(false))

// The scanned item whose extra data the destination can't store (#1841), asked on Windows once
// the scan is done. Defaults to "nothing stays behind".
export const findStreamLeftBehindMock = vi.fn<
  (payload: { previewId: string; volumeId: string; path: string }) => Promise<string | null>
>(() => Promise.resolve(null))

// The home folder a `~` destination expands against, as the backend spells it (an app path).
export const getHomeFolderMock = vi.fn<() => Promise<string>>(() => Promise.resolve('/Users/test'))

// The OS's own home spelling, which the dialog must not read: on Windows it's `C:\Users\…`,
// no app path, and every `~/…` target came back unnamed (#1292).
export const nativeHomeDirMock = vi.fn<() => Promise<string>>(() => Promise.resolve('/Users/test'))
vi.mock('@tauri-apps/api/path', () => ({
  homeDir: () => nativeHomeDirMock(),
}))

vi.mock('#lib/tauri-commands/index.js', () => ({
  getHomeFolder: () => getHomeFolderMock(),
  // The destination's name rules never answer here: the dialog keeps POSIX's.
  getNameRules: vi.fn(() => new Promise(() => {})),
  findStreamLeftBehind: (previewId: string, volumeId: string, path: string) =>
    findStreamLeftBehindMock({ previewId, volumeId, path }),
  estimateOperationCost: vi.fn(() => Promise.resolve([])),
  notifyDialogOpened: vi.fn(() => Promise.resolve()),
  notifyDialogClosed: vi.fn(() => Promise.resolve()),
  getVolumeSpace: vi.fn(() => Promise.resolve({ data: { totalBytes: 1_073_741_824, availableBytes: 524_288_000 } })),
  // Echoes the caller's id, as the backend does.
  startScanPreview: vi.fn((previewId: string) => Promise.resolve({ previewId })),
  cancelScanPreview: vi.fn(() => Promise.resolve()),
  cancelConflictCheck: vi.fn(() => Promise.resolve()),
  onScanPreviewProgress: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewComplete: vi.fn((cb: (e: ScanCompleteEvent) => void) => {
    scanCompleteCb = cb
    return Promise.resolve(() => {
      scanCompleteCb = null
    })
  }),
  onScanPreviewError: vi.fn(() => Promise.resolve(() => {})),
  onScanPreviewCancelled: vi.fn(() => Promise.resolve(() => {})),
  scanVolumeForConflicts: (
    _checkId: string,
    volumeId: string,
    sourceItems: unknown[],
    destPath: string,
    sourceVolumeId?: string,
    sourcePaths?: string[],
    onlyFiles?: NameFilter | null,
  ) => scanVolumeForConflictsMock({ volumeId, sourceItems, destPath, sourceVolumeId, sourcePaths, onlyFiles }),
  destinationExists: (path: string, volumeId?: string) => destinationExistsMock({ path, volumeId }),
  examineArchive: (volumeId: string, archivePath: string) => examineArchiveMock({ volumeId, archivePath }),
  freeArchivePath: (path: string, volumeId: string) => freeArchivePathMock({ path, volumeId }),
  destinationWriteAccess: (volumeId: string, path: string) => destinationWriteAccessMock({ volumeId, path }),
  destinationRootEcho: (volumeId: string, path: string) => destinationRootEchoMock({ volumeId, path }),
  editedDestination: (prefill: string, edited: string, sourcePaths: string[]) =>
    editedDestinationMock({ prefill, edited, sourcePaths }),
  localMoveIsRename: (sourceFolders: string[], destination: string) =>
    localMoveIsRenameMock({ sourceFolders, destination }),
  DEFAULT_VOLUME_ID: 'root',
}))

/** Per-test setting values (`settingOverrides.set(id, value)`) and the spy every write goes
 *  through. Reset before each test. A test file can't re-mock the settings barrel itself:
 *  this module's mock wins once it's imported. */
const hoistedSettings = vi.hoisted(() => ({
  settingOverrides: new Map<string, unknown>(),
  setSettingSpy: vi.fn(),
}))
export const settingOverrides = hoistedSettings.settingOverrides
export const setSettingSpy = hoistedSettings.setSettingSpy

vi.mock('#lib/settings/index.js', () => ({
  getSetting: vi.fn((key: string) =>
    hoistedSettings.settingOverrides.has(key)
      ? hoistedSettings.settingOverrides.get(key)
      : key === 'behavior.archiveCompressionLevel'
        ? 6
        : key === 'fileOperations.runInBackground'
          ? false
          : 500,
  ),
  // Compress mode renders `CompressLevelControl` → `SettingSlider`, which reads
  // its metadata and default through the barrel and writes via `setSetting`.
  setSetting: (key: string, value: unknown) => {
    hoistedSettings.setSettingSpy(key, value)
  },
  getDefaultValue: vi.fn(() => 6),
  onSpecificSettingChange: vi.fn(() => () => {}),
  getSettingDefinition: vi.fn(() => ({
    label: 'Compression level',
    constraints: { min: 1, max: 9, step: 1, sliderStops: [1, 2, 3, 4, 5, 6, 7, 8, 9] },
  })),
}))

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () => [
    { id: 'root', name: 'Macintosh HD', path: '/', category: 'main_volume', isEjectable: false },
    { id: 'ext', name: 'External', path: '/Volumes/External', category: 'attached_volume', isEjectable: true },
    {
      id: 'read-only-disk',
      name: 'Installer',
      path: '/Volumes/Installer',
      category: 'attached_volume',
      isEjectable: true,
      mountIsReadOnly: true,
    },
    {
      id: 'mtp-336592896:65538',
      name: 'Virtual Pixel 9 - SD Card',
      path: '/mtp-20-5/65538',
      category: 'mobile_device',
      isEjectable: true,
      supportsTrash: false,
    },
    {
      id: 'smb://testnas.local/public',
      name: 'NAS share',
      path: 'smb://testnas.local/public',
      category: 'network',
      isEjectable: false,
    },
    {
      id: 's3-photos',
      name: 'photos',
      path: 's3://photos',
      category: 'attached_volume',
      fsType: 's3',
      isEjectable: false,
      capabilities: {
        backendCanWrite: true,
        canExport: true,
        canShareLinks: true,
        canBeIndexed: false,
        renamesCanCopy: true,
        hasOsMountFallback: false,
        canStoreXattrs: false,
        canChangeAttributes: false,
        opensByWorkingCopy: false,
      },
    },
  ],
}))

export function makeConflict(overrides: Partial<VolumeConflictInfo>): VolumeConflictInfo {
  return {
    sourcePath: 'item',
    destPath: 'item',
    sourceSize: 0,
    destSize: 0,
    sourceModified: null,
    destModified: null,
    sourceIsDirectory: false,
    destIsDirectory: false,
    ...overrides,
  }
}

export async function flushMicrotasks(rounds = 8): Promise<void> {
  for (let i = 0; i < rounds; i++) {
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 0)
    })
    await tick()
  }
}

/**
 * Waits for the dialog's next debounced destination check to run and land.
 *
 * ❌ Not a fixed sleep past the debounce: this helper's timer starts before the mount's effect
 * flush starts the debounce's, so a stall in that flush ate the margin and the test read the
 * dialog before the answer arrived. A test asserting something is ABSENT would pass that way.
 */
export async function settleExistsCheck(): Promise<void> {
  const asked = destinationExistsMock.mock.calls.length
  await vi.waitFor(
    () => {
      expect(destinationExistsMock.mock.calls.length).toBeGreaterThan(asked)
    },
    { timeout: 4000 },
  )
  await flushMicrotasks()
}

interface MountOpts {
  presetOnConflict?: string
  onConfirm?: ConfirmFn
  onCancel?: () => void
  operationType?: DialogOperation
  /** The archives among `sourcePaths`; without any, the dialog offers no Extract. */
  extractable?: ExtractableRows
  sourceVolumeId?: string
  /** The destination volume the dialog starts on (= `selectedVolumeId`). */
  currentVolumeId?: string
  sourceFolderPath?: string
  namesItems?: boolean
  isWholeFolder?: boolean
  destinationPath?: string
  /** Rename mode (F2 on a big S3 folder): one source, renamed in place. */
  newName?: string
  sourcePaths?: string[]
  /** Takes the dialog's own confirm, as the MCP `dialog_confirm` does. */
  registerConfirmer?: (confirm: TransferConfirmer) => () => void
  /** The Enter or F2 typed while the opening F5/F6 waited (`pending-press-keys.ts`). */
  queuedKey?: 'Enter' | 'F2'
  /** The operation keys pressed during that wait. */
  queuedOperations?: DialogOperation[]
  /** The selection's top-level counts, as the pane hands them over. Default one each. */
  fileCount?: number
  folderCount?: number
}

export type ConfirmFn = (payload: TransferConfirmPayload) => void

const cleanupDialogs: Array<() => Promise<void>> = []

export function mountDialog(opts: MountOpts = {}): HTMLDivElement {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const dialog = mount(TransferDialog, {
    target,
    props: {
      operationType: opts.operationType ?? 'copy',
      sourcePaths: opts.sourcePaths ?? ['/Users/test/photos', '/Users/test/notes.txt'],
      extractable: opts.extractable,
      destinationPath: opts.destinationPath ?? '/Users/test/dest',
      currentVolumeId: opts.currentVolumeId ?? 'root',
      fileCount: opts.fileCount ?? 1,
      folderCount: opts.folderCount ?? 1,
      sourceFolderPath: opts.sourceFolderPath ?? '/Users/test',
      namesItems: opts.namesItems,
      isWholeFolder: opts.isWholeFolder,
      sourceVolumeId: opts.sourceVolumeId ?? 'root',
      destVolumeId: opts.currentVolumeId ?? 'root',
      presetOnConflict: opts.presetOnConflict,
      newName: opts.newName,
      onConfirm: opts.onConfirm ?? (() => {}),
      registerConfirmer: opts.registerConfirmer,
      queuedKey: opts.queuedKey,
      queuedOperations: opts.queuedOperations,
      onCancel: opts.onCancel ?? (() => {}),
    },
  })
  cleanupDialogs.push(() => unmount(dialog))
  return target
}

export function radioGroup(target: HTMLElement): HTMLElement | null {
  return target.querySelector('.conflict-policy')
}

/** Reads the `data-scan-state` marker off the tallies element. */
export function scanState(target: HTMLElement): string | null {
  return target.querySelector('.scan-stats')?.getAttribute('data-scan-state') ?? null
}

beforeEach(() => {
  settingOverrides.clear()
  setSettingSpy.mockClear()
  scanCompleteCb = null
  scanVolumeForConflictsMock.mockReset()
  scanVolumeForConflictsMock.mockResolvedValue([])
  destinationExistsMock.mockReset()
  destinationExistsMock.mockResolvedValue({ data: true, timedOut: false })
  examineArchiveMock.mockReset()
  examineArchiveMock.mockResolvedValue(READY)
  freeArchivePathMock.mockReset()
  freeArchivePathMock.mockImplementation((payload) => Promise.resolve(payload.path))
  destinationWriteAccessMock.mockReset()
  destinationWriteAccessMock.mockResolvedValue({ kind: 'unknown' })
  destinationRootEchoMock.mockReset()
  destinationRootEchoMock.mockResolvedValue(null)
  editedDestinationMock.mockReset()
  editedDestinationMock.mockImplementation((payload) => Promise.resolve(payload.edited))
  localMoveIsRenameMock.mockReset()
  localMoveIsRenameMock.mockResolvedValue(false)
  startScanPreviewMock.mockClear()
  startScanPreviewMock.mockImplementation((previewId) => Promise.resolve({ previewId }))
  cancelScanPreviewMock.mockClear()
  cancelConflictCheckMock.mockClear()
  pinMintedIds(MINTED_ID)
  document.body.innerHTML = ''
})

afterEach(async () => {
  await Promise.all(cleanupDialogs.splice(0).map((cleanup) => cleanup()))
  document.body.innerHTML = ''
  unpinMintedIds()
})

/** A promise plus its resolver, so a test decides exactly when an async
 *  dependency settles (and can leave it pending indefinitely). */
export function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((r) => {
    resolve = r
  })
  return { promise, resolve }
}

export function confirmButton(target: HTMLElement): HTMLButtonElement {
  const btn = target.querySelector<HTMLButtonElement>('.btn-primary')
  if (!btn) throw new Error('confirm button not rendered')
  return btn
}

export function cancelButton(target: HTMLElement): HTMLButtonElement {
  const btn = Array.from(target.querySelectorAll<HTMLButtonElement>('button')).find(
    (b) => b.textContent.trim() === 'Cancel',
  )
  if (!btn) throw new Error('cancel button not rendered')
  return btn
}

/** The `×` in the dialog chrome. It calls `ModalDialog`'s `onclose` (= `handleCancel`)
 *  directly and is never disabled, so it's the honest way to drive the close path in a
 *  test — unlike the Cancel button, whose `disabled` would swallow the click. */
export function closeButton(target: HTMLElement): HTMLButtonElement {
  const btn = target.querySelector<HTMLButtonElement>('.modal-close-button')
  if (!btn) throw new Error('modal close button not rendered')
  return btn
}

/** Clicks the Copy/Move segmented toggle option by its label. */
export function clickToggle(target: HTMLElement, label: 'Copy' | 'Move' | 'Compress' | 'Extract' | 'zip' | '7z'): void {
  const buttons = Array.from(target.querySelectorAll<HTMLButtonElement>('.tg-root .tg-item'))
  const btn = buttons.find((b) => b.textContent.trim() === label)
  if (!btn) throw new Error(`toggle option "${label}" not found`)
  btn.click()
}

/** Folds out the Compress mode's "Options" (format, level, password); a no-op when already open. */
export async function openCompressOptions(target: HTMLElement): Promise<void> {
  const toggle = target.querySelector<HTMLButtonElement>('.options-row button[aria-expanded="false"]')
  if (toggle) {
    toggle.click()
    await tick()
  }
}

export function pathInput(target: HTMLElement): HTMLInputElement {
  const input = target.querySelector<HTMLInputElement>('input[aria-label="Destination path"]')
  if (!input) throw new Error('path input not found')
  return input
}
