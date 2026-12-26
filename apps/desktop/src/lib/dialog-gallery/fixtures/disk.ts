/**
 * Fixtures for the five dialogs that do real work on mount: `delete-confirmation`,
 * `transfer-confirmation`, `mkdir-confirmation`, `new-file-confirmation`, and
 * `go-to-path`.
 *
 * These are BUILDERS, not data. Everything they'd otherwise invent (names, sizes,
 * folder flags, the listing handle) comes from the `GalleryDiskFixture` that
 * `disk-fixture.ts` resolved from the real fixture directory, so the scan tallies,
 * conflict warnings, and space figures on screen are the real ones. A hand-written
 * item list would have been the one thing this instrument can't do: fake the very
 * numbers the design displays.
 *
 * Raw copy on purpose: this module is dev-only and sits outside the i18n-enforced
 * areas, so fixture strings never reach the message catalog.
 */

import {
  summarizeDeleteItems,
  type DeleteItems,
  type DeleteSourceItem,
} from '#lib/file-operations/delete/delete-dialog-utils.js'
import type { ExtractableRows } from '#lib/file-operations/transfer/extract-types.js'
import type { DialogOperation } from '#lib/file-operations/write-operation-types.js'
import type { ToolInitiator } from '#lib/ui/started-elsewhere-guard.js'
import type { GalleryDiskFixture } from '../gallery-state.svelte'

/** Props of `DeleteDialog.svelte`, minus its callbacks. */
export interface DeleteFixture {
  items: DeleteItems
  sourcePaths: string[]
  sourceFolderPath: string
  isPermanent: boolean
  supportsTrash: boolean
  isFromCursor: boolean
  sourceVolumeId: string
  trashTurnedOff?: boolean
  startedBy?: ToolInitiator
}

/** Props of `TransferDialog.svelte`, minus its callbacks. */
export interface TransferFixture {
  operationType: DialogOperation
  sourcePaths: string[]
  extractable?: ExtractableRows
  destinationPath: string
  direction: 'left' | 'right'
  currentVolumeId: string
  fileCount: number
  folderCount: number
  sourceFolderPath: string
  sourceVolumeId: string
  destVolumeId: string
}

/** Props of `NewFolderDialog.svelte` / `NewFileDialog.svelte`, minus their callbacks. */
export interface NewEntryFixture {
  currentPath: string
  listingId: string
  showHiddenFiles: boolean
  initialName: string
  volumeId: string
}

/** Props of `GoToPathDialog.svelte`, minus its callbacks. */
export interface GoToPathFixture {
  baseDir: string
}

/** A builder turns the resolved fixture directory into one dialog's props. */
export type DiskFixtureBuilder<T> = (disk: GalleryDiskFixture) => T

/**
 * Real entries from the top of the fixture directory's listing, minus the folder
 * the transfer states copy INTO (copying a folder into itself is a different
 * dialog state than the one these rows advertise).
 */
function sources(disk: GalleryDiskFixture, count: number) {
  return disk.entries.filter((entry) => entry.path !== disk.destinationDir).slice(0, count)
}

/**
 * The one fixture entry whose name can't fit the dialog's width. The tree carries a
 * deliberately over-long name for exactly this, so the shortening and its tooltip stay
 * reviewable without anyone having to go find a real file with a monstrous name.
 */
function longestNamed(disk: GalleryDiskFixture) {
  const all = sources(disk, disk.entries.length)
  return all.reduce((longest, entry) => (entry.name.length > longest.name.length ? entry : longest), all[0])
}

/** The same `FileEntry` → `DeleteSourceItem` mapping the production trigger path does. */
function deleteFixture(
  disk: GalleryDiskFixture,
  count: number,
  options: { isPermanent: boolean; supportsTrash?: boolean; entries?: GalleryDiskFixture['entries'] },
): DeleteFixture {
  const entries = options.entries ?? sources(disk, count)
  return {
    items: summarizeDeleteItems(
      entries.map((entry): DeleteSourceItem => ({
        name: entry.name,
        size: entry.size,
        isDirectory: entry.isDirectory,
        isSymlink: entry.isSymlink,
        recursiveSize: entry.recursiveSize,
        recursiveSizeComplete: entry.recursiveSizeComplete,
        recursiveFileCount: entry.recursiveFileCount,
      })),
    ),
    sourcePaths: entries.map((entry) => entry.path),
    sourceFolderPath: disk.root,
    isPermanent: options.isPermanent,
    supportsTrash: options.supportsTrash ?? true,
    // One item is what a cursor delete looks like; several is a selection.
    isFromCursor: count === 1,
    sourceVolumeId: disk.volumeId,
  }
}

function transferFixture(disk: GalleryDiskFixture, operationType: DialogOperation, count: number) {
  const entries = sources(disk, count)
  return {
    operationType,
    sourcePaths: entries.map((entry) => entry.path),
    destinationPath: disk.destinationDir,
    // The pane the files come FROM sits opposite the arrow the dialog draws.
    direction: disk.paneSide === 'left' ? ('right' as const) : ('left' as const),
    currentVolumeId: disk.volumeId,
    fileCount: entries.filter((entry) => !entry.isDirectory).length,
    folderCount: entries.filter((entry) => entry.isDirectory).length,
    sourceFolderPath: disk.root,
    sourceVolumeId: disk.volumeId,
    destVolumeId: disk.volumeId,
  }
}

/**
 * Extract mode over the first five items. The fixture tree holds no archive, so the two rows are a
 * zip that isn't there and a real item that isn't one: the dialog looks into both for real, and says
 * what it finds.
 */
function extractFixture(disk: GalleryDiskFixture): TransferFixture {
  const base = transferFixture(disk, 'extract', 5)
  const missing = { path: `${disk.root}/Testville harbor, July 2026.zip`, name: 'Testville harbor, July 2026.zip' }
  const real = sources(disk, disk.entries.length).find((entry) => !entry.isDirectory)
  const archives = real ? [missing, { path: real.path, name: real.name }] : [missing]
  return {
    ...base,
    sourcePaths: [missing.path, ...base.sourcePaths],
    extractable: { archives, skipped: base.sourcePaths.length + 1 - archives.length },
  }
}

function newEntryFixture(disk: GalleryDiskFixture, initialName: string): NewEntryFixture {
  return {
    currentPath: disk.root,
    listingId: disk.listingId,
    showHiddenFiles: disk.showHiddenFiles,
    initialName,
    volumeId: disk.volumeId,
  }
}

/**
 * A name well past the 255-byte limit, so the length validator's error state is
 * reviewable without typing 300 characters by hand.
 */
const OVER_LONG_NAME = `Every folder name I have ever wanted to type at once ${'and then some more '.repeat(14)}`

/** Keyed by the `delete-confirmation` entry's state ids in `gallery-registry.ts`. */
export const deleteFixtures: Record<string, DiskFixtureBuilder<DeleteFixture> | undefined> = {
  'trash-single': (disk) => deleteFixture(disk, 1, { isPermanent: false }),
  'trash-many': (disk) => deleteFixture(disk, 5, { isPermanent: false }),
  'permanent-single': (disk) => deleteFixture(disk, 1, { isPermanent: true }),
  'permanent-many': (disk) => deleteFixture(disk, 5, { isPermanent: true }),
  // A volume with no Trash (MTP, most network shares): the toggle is gone and
  // permanent is the only option, which is a different dialog to review.
  'no-trash-support': (disk) => deleteFixture(disk, 3, { isPermanent: true, supportsTrash: false }),
  // "Use the trash" turned off in Settings: F8 opens this, permanent, saying why.
  'trash-turned-off': (disk) => ({ ...deleteFixture(disk, 3, { isPermanent: true }), trashTurnedOff: true }),
  'long-name': (disk) => deleteFixture(disk, 1, { isPermanent: false, entries: [longestNamed(disk)] }),
  'started-by-agent': (disk) => ({ ...deleteFixture(disk, 1, { isPermanent: false }), startedBy: 'agent' }),
}

/** Keyed by the `transfer-confirmation` entry's state ids in `gallery-registry.ts`. */
export const transferFixtures: Record<string, DiskFixtureBuilder<TransferFixture> | undefined> = {
  copy: (disk) => transferFixture(disk, 'copy', 5),
  move: (disk) => transferFixture(disk, 'move', 5),
  'copy-single': (disk) => transferFixture(disk, 'copy', 1),
  compress: (disk) => transferFixture(disk, 'compress', 5),
  extract: extractFixture,
}

/** Keyed by the `mkdir-confirmation` entry's state ids in `gallery-registry.ts`. */
export const mkdirFixtures: Record<string, DiskFixtureBuilder<NewEntryFixture> | undefined> = {
  empty: (disk) => newEntryFixture(disk, ''),
  prefilled: (disk) => newEntryFixture(disk, 'Testville harbor, July 2026'),
  // The name of a folder that really is in there, so the conflict warning comes
  // from the live listing rather than from a fixture claiming there's a clash.
  conflict: (disk) => newEntryFixture(disk, disk.existingFolderName),
  'too-long': (disk) => newEntryFixture(disk, OVER_LONG_NAME),
}

/** Keyed by the `new-file-confirmation` entry's state ids in `gallery-registry.ts`. */
export const newFileFixtures: Record<string, DiskFixtureBuilder<NewEntryFixture> | undefined> = {
  empty: (disk) => newEntryFixture(disk, ''),
  prefilled: (disk) => newEntryFixture(disk, 'trip-notes.md'),
  conflict: (disk) => newEntryFixture(disk, disk.existingFileName),
  'too-long': (disk) => newEntryFixture(disk, `${OVER_LONG_NAME}.md`),
}

/** Keyed by the `go-to-path` entry's state ids in `gallery-registry.ts`. */
export const goToPathFixtures: Record<string, DiskFixtureBuilder<GoToPathFixture> | undefined> = {
  'fixture-dir': (disk) => ({ baseDir: disk.root }),
}
