/**
 * The module stand-ins and builders behind the `clipboard-operations` specs:
 * `clipboard-operations.copy-cut.test.ts` and `clipboard-operations.paste.test.ts`.
 */

import { vi, beforeEach } from 'vitest'
import type { VolumeInfo } from '#lib/file-explorer/types.js'
import type { PaneAccess } from '../pane-access'
import type { FilePaneAPI } from '../types'
import type { TransferProgressPropsData } from '../dialogs/dialog-props'
import type { TransferDialogPropsData } from './transfer-operations'
import type { ToastContent, ToastOptions } from '#lib/ui/toast/toast-store.svelte.js'
import type { ClipboardFilesError, ClipboardReadResult } from '#lib/ipc/bindings.js'

const hoistedSpies = vi.hoisted(() => ({
  copyPathsToClipboardSpy: vi.fn<(paths: string[]) => Promise<number>>(),
  cutPathsToClipboardSpy: vi.fn<(paths: string[]) => Promise<number>>(),
  copyRemotePathsToClipboardSpy: vi.fn<(volumeId: string, paths: string[]) => Promise<number>>(),
  cutRemotePathsToClipboardSpy: vi.fn<(volumeId: string, paths: string[]) => Promise<number>>(),
  readClipboardFilesSpy:
    vi.fn<() => Promise<Pick<ClipboardReadResult, 'paths' | 'isCut'> & Partial<ClipboardReadResult>>>(),
  checkHomeFolderGuardSpy: vi.fn<() => Promise<null>>(),
  resolvePathVolumeSpy: vi.fn<(path: string) => Promise<{ volume: { id: string } | null }>>(),
  storedSpellingsSpy: vi.fn<(volumeId: string, paths: string[]) => Promise<string[]>>(),
  addToastSpy: vi.fn<(content: ToastContent, options?: ToastOptions) => string>(),
  retireNextStepToastSpy: vi.fn<(id: string) => void>(),
  resolveSnapshotPathsSpy: vi.fn<() => string[]>(),
  getSnapshotSpy: vi.fn<(id: string) => { volumeId: string } | undefined>(),
  getCommonParentPathSpy: vi.fn<() => string>(),
  pasteClipboardContentAsFileSpy: vi.fn<(deps: { onNothingCreated: () => void }) => Promise<void>>(),
  getLiveShortcutsSpy: vi.fn<(commandId: string) => string[]>(),
  logErrorSpy: vi.fn(),
  getSelectionSnapshotSpy:
    vi.fn<
      (
        listingId: string,
        includeHidden: boolean,
        indices: number[],
        expectedSequence: number,
      ) => Promise<{ paths: string[]; fileCount: number; folderCount: number }>
    >(),
}))
export const {
  copyPathsToClipboardSpy,
  cutPathsToClipboardSpy,
  copyRemotePathsToClipboardSpy,
  cutRemotePathsToClipboardSpy,
  checkHomeFolderGuardSpy,
  readClipboardFilesSpy,
  resolvePathVolumeSpy,
  storedSpellingsSpy,
  addToastSpy,
  retireNextStepToastSpy,
  resolveSnapshotPathsSpy,
  getSnapshotSpy,
  getCommonParentPathSpy,
  pasteClipboardContentAsFileSpy,
  getLiveShortcutsSpy,
  logErrorSpy,
  getSelectionSnapshotSpy,
} = hoistedSpies

vi.mock('#lib/tauri-commands/index.js', async () => ({
  DEFAULT_VOLUME_ID: 'root',
  asListingLookupError: (
    await vi.importActual<typeof import('#lib/tauri-commands/listing-gone.js')>('#lib/tauri-commands/listing-gone.js')
  ).asListingLookupError,
  asClipboardFilesError: (
    await vi.importActual<typeof import('#lib/tauri-commands/clipboard-files.js')>(
      '#lib/tauri-commands/clipboard-files.js',
    )
  ).asClipboardFilesError,
  getSelectionSnapshot: hoistedSpies.getSelectionSnapshotSpy,
  copyPathsToClipboard: hoistedSpies.copyPathsToClipboardSpy,
  cutPathsToClipboard: hoistedSpies.cutPathsToClipboardSpy,
  copyRemotePathsToClipboard: hoistedSpies.copyRemotePathsToClipboardSpy,
  cutRemotePathsToClipboard: hoistedSpies.cutRemotePathsToClipboardSpy,
  checkHomeFolderGuard: hoistedSpies.checkHomeFolderGuardSpy,
  readClipboardFiles: hoistedSpies.readClipboardFilesSpy,
  resolvePathVolume: hoistedSpies.resolvePathVolumeSpy,
  storedSpellings: hoistedSpies.storedSpellingsSpy,
}))

vi.mock('#lib/ui/toast/index.js', () => ({
  addToast: hoistedSpies.addToastSpy,
  // Pane-tagged toasts (paste refusals, paste-as-file) funnel into the same spy,
  // dropping the pane arg so the message/options assertions below cover both.
  addToastForPane: (_pane: unknown, content: ToastContent, options?: ToastOptions) =>
    hoistedSpies.addToastSpy(content, options),
}))

vi.mock('#lib/ui/toast/next-step-toast.js', async () => ({
  nextStepToast: (
    await vi.importActual<typeof import('#lib/ui/toast/next-step-toast.js')>('#lib/ui/toast/next-step-toast.js')
  ).nextStepToast,
  retireNextStepToast: hoistedSpies.retireNextStepToastSpy,
}))

// The no-file-URL fallback lives in its own module (unit-tested in
// `paste-clipboard-as-file.test.ts`); here we only assert the DISPATCH into it.
vi.mock('./paste-clipboard-as-file', () => ({
  pasteClipboardContentAsFile: hoistedSpies.pasteClipboardContentAsFileSpy,
}))

vi.mock('#lib/search/snapshot-store.svelte.js', () => ({
  resolveSnapshotPaths: hoistedSpies.resolveSnapshotPathsSpy,
  // The volume the snapshot's search covered, which the clipboard gate classifies.
  getSnapshot: hoistedSpies.getSnapshotSpy,
  // Pure namespace arithmetic with no store state behind it, so the mock keeps
  // the real shape rather than a spy.
  snapshotIdFromPanePath: (path: string) =>
    path.startsWith('search-results://') ? path.slice('search-results://'.length) : null,
}))

// `transfer-entry` (the shared guard chain) imports `getDestinationVolumeInfo`
// from here too, so the mock must export it. Keep it a thin lookup matching the
// real one so the read-only paste guard exercises real behavior off the
// per-test volumes list.
vi.mock('./transfer-operations', async () => ({
  buildTransferPropsFromDroppedPaths: (
    await vi.importActual<typeof import('./transfer-operations')>('./transfer-operations')
  ).buildTransferPropsFromDroppedPaths,
  getCommonParentPath: hoistedSpies.getCommonParentPathSpy,
  getDestinationVolumeInfo: (volumeId: string, volumes: { id: string; name: string; mountIsReadOnly?: boolean }[]) => {
    const v = volumes.find((vol) => vol.id === volumeId)
    return v ? { name: v.name, mountIsReadOnly: v.mountIsReadOnly ?? false } : undefined
  },
}))

// The MTP / snapshot refusals read the capability table via `capabilitiesFor`,
// which resolves fsType/category from the volume store for real ids. The two
// virtual ids ('network' / 'search-results') short-circuit before the lookup;
// MTP ids ('mtp-…') classify via `volumeScheme` without needing the store.
// An empty store is enough for every id this suite exercises.
const hoistedVolumes = vi.hoisted(() => ({ list: [] as VolumeInfo[] }))
export const volumeStore = hoistedVolumes
vi.mock('#lib/stores/volume-store.svelte.js', () => ({ getVolumes: () => hoistedVolumes.list }))

// The refusal toasts NAME the key bound to `file.copy` / `file.move`, which is
// why this is a spy rather than the real store: a test can rebind one and watch
// the sentence follow. The display form equals the canonical one for these combos
// (no ⌫-style glyphs), so the stub hands the live key back as is.
vi.mock('#lib/shortcuts/reactive-shortcuts.svelte.js', () => ({
  shortcutAsText: (commandId: string) => hoistedSpies.getLiveShortcutsSpy(commandId)[0],
}))

vi.mock('#lib/logging/logger.js', () => ({
  getAppLogger: () => ({ error: hoistedSpies.logErrorSpy, warn: vi.fn(), info: vi.fn(), debug: vi.fn() }),
}))

import { createClipboardOperations as createOperations } from './clipboard-operations'
import { createPendingPressKeys } from './pending-press-keys'

export const createClipboardOperations = (
  access: PaneAccess,
  dialogs: ReturnType<typeof buildDialogs>,
  keys = createPendingPressKeys(),
) => createOperations(access, dialogs, keys)

/** Builds a `FilePaneAPI` stub exposing only the members the clipboard path reads. */
export function buildPaneRef(
  overrides: Partial<{
    listingId: string | null
    hasParent: boolean
    selectedIndices: number[]
    cursorIndex: number
    currentPath: string
  }> = {},
): FilePaneAPI {
  const stub = {
    getListingId: () => ('listingId' in overrides ? overrides.listingId : 'listing-1'),
    getLastSequence: () => 0,
    hasParentEntry: () => overrides.hasParent ?? false,
    getSelectedIndices: () => overrides.selectedIndices ?? [],
    getCursorIndex: () => overrides.cursorIndex ?? 0,
    getCurrentPath: () => overrides.currentPath ?? '/Users/x/dir',
  }
  return stub as unknown as FilePaneAPI
}

interface AccessConfig {
  focusedPane?: 'left' | 'right'
  paneRef?: FilePaneAPI | undefined
  volumeId?: string
  path?: string
  showHiddenFiles?: boolean
  volumes?: { id: string; name: string; path?: string; mountIsReadOnly?: boolean }[]
}

export function buildAccess(config: AccessConfig = {}): PaneAccess {
  return {
    getPaneRef: () => ('paneRef' in config ? config.paneRef : buildPaneRef()),
    getPanePath: () => config.path ?? '/dest/dir',
    getPaneVolumeId: () => config.volumeId ?? 'root',
    getPaneHistory: () => ({ stack: [], currentIndex: 0 }),
    getFocusedPane: () => config.focusedPane ?? 'left',
    otherPane: (pane) => (pane === 'left' ? 'right' : 'left'),
    getShowHiddenFiles: () => config.showHiddenFiles ?? true,
    getVolumes: () => (config.volumes ?? []) as unknown as ReturnType<PaneAccess['getVolumes']>,
    focusActivePane: () => {},
  }
}

export const dialogsStub = {
  startTransferProgress: vi.fn<(props: TransferProgressPropsData) => void>(),
  showTransfer: vi.fn<(props: TransferDialogPropsData) => void>(),
  // `showAlert(title, message)` mirrors the real (unconverted) `DialogState.showAlert`
  // (`dialog-state.svelte.ts`): title and message are both `string` in production too,
  // and every real call site passes them in this fixed order. Converting this stub to
  // an object payload would misrepresent it: `clipboard-operations.ts` (untouched, out
  // of scope here) calls `dialogs.showAlert(title, message)` positionally, so the mock
  // must keep matching that shape.
  // eslint-disable-next-line cmdr/no-confusable-callback-params -- fixed, well-known pair mirroring real showAlert(title, message), never reordered; see comment above
  showAlert: vi.fn<(title: string, message: string) => void>(),
}

export function buildDialogs() {
  return dialogsStub as unknown as Parameters<typeof createOperations>[1]
}

beforeEach(() => {
  vi.clearAllMocks()
  volumeStore.list = []
  checkHomeFolderGuardSpy.mockResolvedValue(null)
  // An unplaceable path is the default: the paste resolves to `root`, the honest unknown.
  resolvePathVolumeSpy.mockResolvedValue({ volume: null })
  // Every pasted path is already its volume's own spelling unless a test says otherwise.
  storedSpellingsSpy.mockImplementation((_volumeId, paths) => Promise.resolve(paths))
  // A snapshot of a boot-disk search unless a test says otherwise.
  getSnapshotSpy.mockReturnValue({ volumeId: 'root' })
  // The shipped defaults, unless a test rebinds one.
  getLiveShortcutsSpy.mockImplementation((commandId) => (commandId === 'file.move' ? ['F6'] : ['F5']))
})

/** The kinds whose files travel in Cmdr's own clipboard format, as their panes hold them. */
export const REMOTE_PANES = [
  { kind: 'mtp', id: 'mtp-0-1:65537', root: 'mtp://mtp-0-1/65537', category: 'mobile_device' },
  { kind: 'adb', id: 'adb-12345678', root: 'adb://12345678', category: 'mobile_device' },
  { kind: 'sftp', id: 'sftp-nas-22-test_user_1', root: 'sftp://test_user_1@testnas.local:22', category: 'network' },
  { kind: 'webdav', id: 'webdav-nc-test_user_1', root: 'webdav://test_user_1@testnas.local', category: 'network' },
  { kind: 's3', id: 's3-r2-photos-1a2b', root: 's3://r2-photos-1a2b/bucket', category: 'network' },
  { kind: 'nfs', id: 'nfs-testnas-export', root: 'nfs://testnas.local/export', category: 'network' },
]

/** What the clipboard commands reject with when they refuse, built from the real class. */
export async function failure(error: ClipboardFilesError) {
  const { ClipboardFilesFailure } = await vi.importActual<typeof import('#lib/tauri-commands/clipboard-files.js')>(
    '#lib/tauri-commands/clipboard-files.js',
  )
  return new ClipboardFilesFailure(error)
}
