/**
 * "Move into the archive": what a finished compress does with its originals.
 *
 * The originals go only after a COMPLETED compress (the backend publishes the
 * archive only after reading it back), only when every one of them went in, and
 * only through the ordinary delete flow: the trash where the source has one,
 * else the permanent-delete confirmation, which always asks.
 */

import { describe, it, expect, vi } from 'vitest'
import {
  keptOriginalsMessage,
  compressedSourcesFate,
  removeCompressedSources,
  type CompressMoveDeps,
} from './compress-move-sources'
import type { TransferCompletePayload, TransferProgressPropsData } from '../dialogs/dialog-props'
import type { VolumeInfo } from '../../types'

function compressProps(overrides: Partial<TransferProgressPropsData> = {}): TransferProgressPropsData {
  return {
    operationType: 'compress',
    sourcePaths: ['/test/src/a.txt', '/test/src/photos'],
    sourceFolderPath: '/test/src',
    sourcePaneSide: 'left',
    destinationPath: '/test/dst/src.zip',
    direction: 'right',
    previewId: 'preview-1',
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    fileCount: 1,
    folderCount: 1,
    initiator: 'user',
    duplicateFollowUp: 'nothing',
    compressMovesSources: true,
    ...overrides,
  }
}

function completed(overrides: Partial<TransferCompletePayload> = {}): TransferCompletePayload {
  return {
    filesProcessed: 12,
    leftOut: null,
    askedAboutArchive: null,
    filesSkipped: 0,
    bytesProcessed: 4096,
    appearedDuringMove: null,
    topLevelSkipped: null,
    refused: null,
    metadataLeftBehind: null,
    mayBeDeleted: null,
    lockedKept: null,
    durabilityUnconfirmed: null,
    alreadyGone: null,
    attributeSkips: null,
    skipReasons: [],
    outOfReach: null,
    keptAside: [],
    unlistedInArchive: 0,
    sourceUnchecked: false,
    foldersRemoved: 0,
    nothingLeft: false,
    leftOutByFilter: 0,
    ...overrides,
  }
}

const LOCAL_DISK = { id: 'root', supportsTrash: true } as VolumeInfo
const NO_TRASH_STICK = { id: 'stick-1', supportsTrash: false } as VolumeInfo

function makeDeps(overrides: Partial<CompressMoveDeps> = {}): CompressMoveDeps {
  return {
    getVolumes: () => [LOCAL_DISK, NO_TRASH_STICK],
    usesTrash: () => true,
    cloudRouting: vi.fn(() =>
      Promise.resolve({ onlineOnly: null, folderMayHoldOnlineOnly: false, alreadyInTrash: false }),
    ),
    statKinds: vi.fn((paths: string[]) => Promise.resolve(paths.map((p) => !p.includes('.')))),
    startTrash: vi.fn(),
    confirmDelete: vi.fn(),
    keptOriginals: vi.fn(),
    ...overrides,
  }
}

describe('compressedSourcesFate', () => {
  it('leaves an ordinary compress alone', () => {
    expect(compressedSourcesFate(compressProps({ compressMovesSources: undefined }), completed())).toEqual({
      kind: 'untouched',
    })
  })

  it('leaves every other operation alone, even one wrongly carrying the flag', () => {
    expect(compressedSourcesFate(compressProps({ operationType: 'copy' }), completed())).toEqual({
      kind: 'untouched',
    })
  })

  it('removes the originals once every one of them went into the archive', () => {
    expect(compressedSourcesFate(compressProps(), completed())).toEqual({ kind: 'remove' })
  })

  it('keeps every original when the compress left anything out (a link, a special file)', () => {
    expect(compressedSourcesFate(compressProps(), completed({ filesSkipped: 2 }))).toEqual({
      kind: 'keep',
      reason: 'leftOut',
      skipped: 2,
    })
  })

  it('removes the rest when an original had left before the compress got its turn', () => {
    const skipReasons = [{ reason: 'sourceGone' as const, count: 1 }]
    const topLevelSkipped = { files: 0, folders: 0, kindUnknown: 1 }
    const left = completed({ filesSkipped: 1, skipReasons, topLevelSkipped })
    expect(compressedSourcesFate(compressProps(), left)).toEqual({ kind: 'remove' })
    // A link beside it still keeps them all, and is the only one counted.
    const andALink = completed({ filesSkipped: 2, skipReasons, topLevelSkipped })
    expect(compressedSourcesFate(compressProps(), andALink)).toEqual({ kind: 'keep', reason: 'leftOut', skipped: 1 })
  })

  it('says nothing about the originals when every one had left, since a notice did', () => {
    const payload = completed({
      filesProcessed: 2,
      filesSkipped: 2,
      skipReasons: [{ reason: 'sourceGone', count: 2 }],
      nothingLeft: true,
    })
    expect(compressedSourcesFate(compressProps(), payload)).toEqual({ kind: 'untouched' })
  })

  it('keeps every original when a whole top-level item landed nothing', () => {
    const payload = completed({ topLevelSkipped: { files: 0, folders: 1, kindUnknown: 0 } })
    expect(compressedSourcesFate(compressProps(), payload)).toEqual({ kind: 'keep', reason: 'leftOut', skipped: 1 })
  })

  it('keeps every original when Cmdr can’t open the archive, since nothing read it back', () => {
    const payload = completed({ askedAboutArchive: { kind: 'madeAnyway' } })
    const kept = compressedSourcesFate(compressProps(), payload)
    expect(kept).toEqual({ kind: 'keep', reason: 'cannotOpen' })
    expect(keptOriginalsMessage({ kind: 'keep', reason: 'cannotOpen' })).toBe(
      'The originals stayed where they were: Cmdr can’t open the archive to check that everything is in it.',
    )
  })

  it('removes the originals of a zip made in place of a 7z, which Cmdr did read back', () => {
    const payload = completed({ askedAboutArchive: { kind: 'madeZip', path: '/Backups/photos (1).zip' } })
    expect(compressedSourcesFate(compressProps(), payload)).toEqual({ kind: 'remove' })
  })

  it('keeps every original when the archive’s flush to the disk wasn’t confirmed', () => {
    const payload = completed({ durabilityUnconfirmed: { volumeName: null } })
    expect(compressedSourcesFate(compressProps(), payload)).toEqual({ kind: 'keep', reason: 'notConfirmedOnDisk' })
  })
})

describe('removeCompressedSources', () => {
  it('trashes the originals in the background, the way the delete dialog’s F2 does', async () => {
    const deps = makeDeps()
    await removeCompressedSources(compressProps(), completed(), 'op-compress', deps)

    expect(deps.startTrash).toHaveBeenCalledOnce()
    expect(deps.startTrash).toHaveBeenCalledWith(
      expect.objectContaining({
        operationType: 'trash',
        sourcePaths: ['/test/src/a.txt', '/test/src/photos'],
        sourceFolderPath: '/test/src',
        sourceVolumeId: 'root',
        previewId: null,
        fileCount: 1,
        folderCount: 1,
        initiator: 'user',
        startInBackground: true,
      }),
    )
    expect(deps.confirmDelete).not.toHaveBeenCalled()
  })

  it('never carries the compress’s own fields into the trash', async () => {
    const deps = makeDeps()
    await removeCompressedSources(
      compressProps({ compressPassword: 'test-password-1' }),
      completed(),
      'op-compress',
      deps,
    )

    const trash = vi.mocked(deps.startTrash).mock.calls[0]?.[0]
    expect(trash).not.toHaveProperty('compressPassword')
    expect(trash).not.toHaveProperty('compressMovesSources')
    expect(trash).not.toHaveProperty('destinationPath')
  })

  it('asks before a permanent delete where the source has no trash', async () => {
    const deps = makeDeps()
    const props = compressProps({ sourceVolumeId: 'stick-1', sourcePaths: ['/Volumes/stick/a.txt'] })
    await removeCompressedSources(props, completed(), 'op-compress', deps)

    expect(deps.startTrash).not.toHaveBeenCalled()
    expect(deps.confirmDelete).toHaveBeenCalledWith(
      expect.objectContaining({
        sourcePaths: ['/Volumes/stick/a.txt'],
        isPermanent: true,
        supportsTrash: false,
        sourceVolumeId: 'stick-1',
      }),
    )
  })

  it('asks before a permanent delete when trashing would download online-only cloud files', async () => {
    const deps = makeDeps({
      cloudRouting: () => Promise.resolve({ onlineOnly: 'all', folderMayHoldOnlineOnly: false, alreadyInTrash: false }),
    })
    await removeCompressedSources(compressProps(), completed(), 'op-compress', deps)

    expect(deps.startTrash).not.toHaveBeenCalled()
    expect(deps.confirmDelete).toHaveBeenCalledWith(
      expect.objectContaining({ isPermanent: true, supportsTrash: false, cloudOnlineOnly: 'all' }),
    )
  })

  it('lets the delete dialog’s own scan decide when a folder may hold online-only files', async () => {
    const deps = makeDeps({
      cloudRouting: () => Promise.resolve({ onlineOnly: null, folderMayHoldOnlineOnly: true, alreadyInTrash: false }),
    })
    await removeCompressedSources(compressProps(), completed(), 'op-compress', deps)

    expect(deps.startTrash).not.toHaveBeenCalled()
    expect(deps.confirmDelete).toHaveBeenCalledWith(
      expect.objectContaining({ isPermanent: false, supportsTrash: true, cloudFolderMayHoldOnlineOnly: true }),
    )
  })

  it('takes the delete confirmation, never the trash, when the trash is turned off in Settings', async () => {
    const deps = makeDeps({ usesTrash: () => false })
    await removeCompressedSources(compressProps(), completed(), 'op-compress', deps)

    expect(deps.startTrash).not.toHaveBeenCalled()
    // The confirmation's own door (`showDeleteConfirmation`) applies the setting and its banner.
    expect(deps.confirmDelete).toHaveBeenCalledWith(expect.objectContaining({ supportsTrash: true }))
  })

  it('lists each original in the delete dialog by name and kind', async () => {
    const deps = makeDeps({ getVolumes: () => [{ id: 'root', supportsTrash: false } as VolumeInfo] })
    await removeCompressedSources(compressProps(), completed(), 'op-compress', deps)

    const dialog = vi.mocked(deps.confirmDelete).mock.calls[0]?.[0]
    expect(dialog.items.preview.map((item) => [item.name, item.isDirectory])).toEqual([
      ['a.txt', false],
      ['photos', true],
    ])
    expect(dialog.items.fileCount).toBe(1)
    expect(dialog.items.folderCount).toBe(1)
  })

  it('counts the folders of a network drive or a phone, whose paths the Mac can’t stat', async () => {
    const deps = makeDeps({ statKinds: (paths) => Promise.resolve(paths.map(() => null)) })
    const props = compressProps({
      sourceVolumeId: 'stick-1',
      sourcePaths: ['/mtp-1/1/DCIM', '/mtp-1/1/a.txt', '/mtp-1/1/Music'],
      fileCount: 1,
      folderCount: 2,
    })
    await removeCompressedSources(props, completed(), 'op-compress', deps)

    const dialog = vi.mocked(deps.confirmDelete).mock.calls[0]?.[0]
    expect(dialog.items).toMatchObject({ fileCount: 1, folderCount: 2 })
  })

  it('shows a folder as one when the selection held nothing but folders', async () => {
    const deps = makeDeps({ statKinds: (paths) => Promise.resolve(paths.map(() => null)) })
    const props = compressProps({
      sourceVolumeId: 'stick-1',
      sourcePaths: ['/mtp-1/1/DCIM'],
      fileCount: 0,
      folderCount: 1,
    })
    await removeCompressedSources(props, completed(), 'op-compress', deps)

    const dialog = vi.mocked(deps.confirmDelete).mock.calls[0]?.[0]
    expect(dialog.items.preview.map((item) => item.isDirectory)).toEqual([true])
  })

  it('opens the confirmation as one nobody pressed a key for, so a stray Enter can’t answer it', async () => {
    const deps = makeDeps()
    await removeCompressedSources(compressProps({ sourceVolumeId: 'stick-1' }), completed(), 'op-compress', deps)

    expect(deps.confirmDelete).toHaveBeenCalledWith(
      expect.objectContaining({ opensOnItsOwn: true, archiveName: 'src.zip' }),
    )
  })

  it('says the originals are inside an archive when they are, and never asks about cloud files there', async () => {
    const deps = makeDeps()
    const props = compressProps({ sourceFolderPath: '/test/box.zip/in', sourcePaths: ['/test/box.zip/in/a.txt'] })
    await removeCompressedSources(props, completed(), 'op-compress', deps)

    expect(deps.cloudRouting).not.toHaveBeenCalled()
    expect(deps.confirmDelete).toHaveBeenCalledWith(
      expect.objectContaining({ isArchive: true, isPermanent: true, supportsTrash: false }),
    )
  })

  it('names the compress on both ways out, so each can keep what changed since', async () => {
    const trash = makeDeps()
    await removeCompressedSources(compressProps(), completed(), 'op-compress', trash)
    expect(trash.startTrash).toHaveBeenCalledWith(expect.objectContaining({ packedBy: 'op-compress' }))

    const asks = makeDeps()
    await removeCompressedSources(compressProps({ sourceVolumeId: 'stick-1' }), completed(), 'op-compress', asks)
    expect(asks.confirmDelete).toHaveBeenCalledWith(expect.objectContaining({ packedBy: 'op-compress' }))
  })

  it('never lets the delete go unguarded when the compress has no id', async () => {
    const deps = makeDeps()
    await removeCompressedSources(compressProps({ sourceVolumeId: 'stick-1' }), completed(), null, deps)
    expect(deps.confirmDelete).toHaveBeenCalledWith(expect.objectContaining({ packedBy: '' }))
  })

  it('keeps the originals and says so when the compress left something out', async () => {
    const deps = makeDeps()
    await removeCompressedSources(compressProps(), completed({ filesSkipped: 3 }), 'op-compress', deps)

    expect(deps.keptOriginals).toHaveBeenCalledWith({ kind: 'keep', reason: 'leftOut', skipped: 3 })
    expect(deps.startTrash).not.toHaveBeenCalled()
    expect(deps.confirmDelete).not.toHaveBeenCalled()
  })

  it('does nothing at all for an ordinary compress', async () => {
    const deps = makeDeps()
    await removeCompressedSources(compressProps({ compressMovesSources: false }), completed(), 'op-compress', deps)

    expect(deps.cloudRouting).not.toHaveBeenCalled()
    expect(deps.startTrash).not.toHaveBeenCalled()
    expect(deps.confirmDelete).not.toHaveBeenCalled()
    expect(deps.keptOriginals).not.toHaveBeenCalled()
  })

  it('names the zip it settled for in the delete confirmation', async () => {
    const deps = makeDeps({ usesTrash: () => false })
    const made = completed({ askedAboutArchive: { kind: 'madeZip', path: '/Backups/photos (1).zip' } })
    await removeCompressedSources(compressProps(), made, 'op-compress', deps)
    expect(deps.confirmDelete).toHaveBeenCalledWith(expect.objectContaining({ archiveName: 'photos (1).zip' }))
  })
})
