/**
 * Which backend command a confirmed transfer routes to, and what it carries.
 *
 * Birth is a pure function of the config now, so these cases need no dialog, no
 * session, and no event plumbing: call `dispatchTransferOperation` and look at
 * which mocked command it reached for. The routing that isn't obvious from the
 * operation type is the move one: there is one move door, and the frontend picks no
 * engine for it. The backend routes a local move, a `.zip` either way, and the rest.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('#lib/tauri-commands/index.js', () => ({
  copyBetweenVolumes: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'copy' })),
  moveBetweenVolumes: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'move' })),
  renameByMove: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'move' })),
  extractArchive: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'copy' })),
  compressFiles: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'copy' })),
  deleteFiles: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'delete' })),
  trashFiles: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'trash' })),
  changeAttributes: vi.fn(() => Promise.resolve({ operationId: 'op-1', operationType: 'attributes' })),
  DEFAULT_VOLUME_ID: 'root',
}))

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(() => Promise.resolve()) }))

const { sharedLogger } = vi.hoisted(() => ({
  sharedLogger: { debug: vi.fn(), info: vi.fn(), warn: vi.fn(), error: vi.fn() },
}))
vi.mock('#lib/logging/logger.js', () => ({ getAppLogger: () => sharedLogger }))

vi.mock('#lib/settings/index.js', () => ({
  // Key-aware so the archive compression level is distinguishable from the
  // progress-interval / max-conflicts settings (all others resolve to 200).
  getSetting: vi.fn((key: string) =>
    key === 'behavior.archiveCompressionLevel' ? 6 : key === 'fileOperations.osJunkFiles' ? 'ask' : 200,
  ),
}))

import { emit } from '@tauri-apps/api/event'
import { dispatchTransferOperation, startTransferOperation, type TransferDispatchConfig } from './transfer-dispatch'
import {
  copyBetweenVolumes,
  moveBetweenVolumes,
  renameByMove,
  compressFiles,
  deleteFiles,
  trashFiles,
  changeAttributes,
  extractArchive,
} from '#lib/tauri-commands/index.js'

function makeConfig(over: Partial<TransferDispatchConfig> = {}): TransferDispatchConfig {
  return {
    operationType: 'copy',
    sourcePaths: ['/src/file.txt'],
    destinationPath: '/dst',
    previewId: null,
    sourceVolumeId: 'root',
    destVolumeId: 'root',
    conflictResolution: 'stop',
    preKnownConflicts: [],
    itemSizes: [],
    initiator: 'user',
    ...over,
  }
}

beforeEach(() => {
  vi.clearAllMocks()
})

describe('dispatchTransferOperation: routing', () => {
  it('dispatches a move in rename mode through renameByMove, with the volume move config', async () => {
    await dispatchTransferOperation(
      makeConfig({
        operationType: 'move',
        sourceVolumeId: 's3-acct',
        destVolumeId: 's3-acct',
        sourcePaths: ['/bucket/photos'],
        destinationPath: '/bucket',
        newName: 'pictures',
        previewId: 'preview-9',
        conflictResolution: 'stop',
      }),
    )
    expect(renameByMove).toHaveBeenCalledWith(
      's3-acct',
      '/bucket/photos',
      '/bucket',
      'pictures',
      {
        conflictResolution: 'stop',
        progressIntervalMs: 200,
        maxConflictsToShow: 200,
        previewId: 'preview-9',
        preKnownConflicts: [],
        compressionLevel: 6,
        osJunkFiles: 'include',
        warnedOfLostStreams: false,
        firstStartedByAgent: false,
        pastesCut: false,
      },
      'user',
    )
    expect(moveBetweenVolumes).not.toHaveBeenCalled()
  })

  it('extracts the archive a copy names, and never copies the archive file', async () => {
    await dispatchTransferOperation(
      makeConfig({
        sourcePaths: ['/src/photos.zip'],
        sourceVolumeId: 'ext',
        extract: { archivePath: '/src/photos.zip', landing: 'loose' },
        conflictResolution: 'skip',
        spaceShortfall: 'proceed',
        acceptHiddenLinks: true,
      }),
    )
    expect(extractArchive).toHaveBeenCalledExactlyOnceWith(
      'ext',
      '/src/photos.zip',
      'root',
      '/dst',
      'loose',
      expect.objectContaining({
        conflictResolution: 'skip',
        previewId: null,
        preKnownConflicts: [],
        spaceShortfall: 'proceed',
        acceptHiddenLinks: true,
        compressionLevel: 6,
      }),
      'user',
    )
    expect(copyBetweenVolumes).not.toHaveBeenCalled()
  })

  it('dispatches a local copy through copyBetweenVolumes', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'copy' }))
    expect(copyBetweenVolumes).toHaveBeenCalledTimes(1)
  })

  it.each([
    ['a local move', 'root', 'root', ['/src/file.txt'], '/dst'],
    ['a cross-volume move', 'mtp-1', 'root', ['/src/file.txt'], '/dst'],
    ['a move INTO a zip', 'root', 'root', ['/left/file.txt'], '/left/foo.zip/inner'],
    ['a move into the zip ROOT (F6 into an open zip)', 'root', 'root', ['/right/file-a.txt'], '/left/foo.zip'],
    ['a move OUT of a zip', 'root', 'root', ['/left/foo.zip/inner.txt'], '/right'],
    ['a move of the ARCHIVE FILE itself', 'root', 'root', ['/left/foo.zip'], '/right'],
    ['a move of Office documents', 'root', 'root', ['/left/report.docx', '/left/sheet.xlsx'], '/right'],
    ['a move out of a document container', 'root', 'root', ['/left/report.docx/word/document.xml'], '/right'],
  ])('sends %s through moveBetweenVolumes, whatever the volumes and paths', async (_name, from, to, sources, dest) => {
    // One move door: the backend's dispatcher asks "both local?" and "inside an archive?", so
    // the frontend can't pick an engine wrongly, and the same call reaches every one of them.
    await dispatchTransferOperation(
      makeConfig({
        operationType: 'move',
        sourceVolumeId: from,
        destVolumeId: to,
        sourcePaths: sources,
        destinationPath: dest,
      }),
    )
    expect(moveBetweenVolumes).toHaveBeenCalledTimes(1)
    expect(moveBetweenVolumes).toHaveBeenCalledWith(from, sources, to, dest, expect.anything(), 'user')
  })

  it('sends a move with no destination volume to the boot volume', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'move', destVolumeId: undefined }))
    expect(vi.mocked(moveBetweenVolumes).mock.calls[0][2]).toBe('root')
  })

  it('dispatches delete through deleteFiles', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'delete' }))
    expect(deleteFiles).toHaveBeenCalledTimes(1)
  })

  it('dispatches trash through trashFiles', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'trash' }))
    expect(trashFiles).toHaveBeenCalledTimes(1)
  })

  it('dispatches Change attributes through changeAttributes, with the touched change and the source volume', async () => {
    const change = {
      modeOn: 0,
      modeOff: 0o020,
      flagsOn: [],
      flagsOff: [],
      dosOn: [],
      dosOff: [],
      smartExecute: false,
      inside: null,
    }
    await dispatchTransferOperation(
      makeConfig({
        operationType: 'attributes',
        sourceVolumeId: 'sftp-1',
        sourcePaths: ['/a', '/b'],
        attributesChange: change,
      }),
    )
    expect(changeAttributes).toHaveBeenCalledWith('sftp-1', ['/a', '/b'], change, 200, 'user')
    expect(copyBetweenVolumes).not.toHaveBeenCalled()
  })
})

describe('dispatchTransferOperation: a compress that moves its sources', () => {
  it('packs two same-named sources under both names, so every original it removes is in the archive', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', compressMovesSources: true }))
    expect(vi.mocked(compressFiles).mock.calls[0]?.[4]).toMatchObject({ conflictResolution: 'rename' })
  })

  it('asks the backend to remember the originals, and an ordinary compress not to', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', compressMovesSources: true }))
    await dispatchTransferOperation(makeConfig({ operationType: 'compress' }))
    const remembered = vi.mocked(compressFiles).mock.calls.map((call) => call[4]?.rememberOriginals)
    expect(remembered).toEqual([true, false])
  })

  it('names the compress on the delete of its originals, and on their trash', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'delete', packedBy: 'op-compress' }))
    expect(vi.mocked(deleteFiles).mock.calls[0]?.[1]).toMatchObject({ packedBy: 'op-compress' })
    await dispatchTransferOperation(makeConfig({ operationType: 'trash', packedBy: 'op-compress' }))
    expect(vi.mocked(trashFiles).mock.calls[0]?.[2]).toMatchObject({ packedBy: 'op-compress' })
  })

  it('keeps the fixed overwrite policy for an ordinary compress', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress' }))
    expect(vi.mocked(compressFiles).mock.calls[0]?.[4]).toMatchObject({ conflictResolution: 'overwrite' })
  })
})

describe('dispatchTransferOperation: a password-protected compress', () => {
  it('hands compressFiles the password as { password }', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', compressPassword: 'test-password-1' }))
    expect(compressFiles).toHaveBeenCalledWith(
      'root',
      ['/src/file.txt'],
      'root',
      '/dst',
      expect.anything(),
      { password: 'test-password-1' },
      'user',
    )
  })

  it('hands a 7z the filename choice with the password, only as true', async () => {
    await dispatchTransferOperation(
      makeConfig({
        operationType: 'compress',
        destinationPath: '/dst/a.7z',
        compressPassword: 'test-password-1',
        compressEncryptFilenames: true,
      }),
    )
    expect(vi.mocked(compressFiles).mock.calls[0]?.[3]).toBe('/dst/a.7z')
    expect(vi.mocked(compressFiles).mock.calls[0]?.[5]).toEqual({ password: 'test-password-1', encryptFilenames: true })
  })

  it('sends no encryptFilenames for a zip (the dialog never sets it) or an unset choice', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', compressPassword: 'test-password-1' }))
    await dispatchTransferOperation(
      makeConfig({ operationType: 'compress', compressPassword: 'test-password-1', compressEncryptFilenames: false }),
    )
    for (const call of vi.mocked(compressFiles).mock.calls) {
      expect(call[5]).toEqual({ password: 'test-password-1' })
    }
  })

  it('never sends the filename choice without a password', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', compressEncryptFilenames: true }))
    expect(vi.mocked(compressFiles).mock.calls[0]?.[5]).toBeNull()
  })

  it('passes null (unencrypted) when no password was set', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress' }))
    expect(vi.mocked(compressFiles).mock.calls[0]?.[5]).toBeNull()
  })

  it('treats an empty password as none, never as a zero-length lock', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', compressPassword: '' }))
    expect(vi.mocked(compressFiles).mock.calls[0]?.[5]).toBeNull()
  })

  it('gives no other operation a password to carry', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'copy', compressPassword: 'test-password-1' }))
    expect(JSON.stringify(vi.mocked(copyBetweenVolumes).mock.calls)).not.toContain('test-password-1')
  })

  it('writes the password to no log line, started or refused', async () => {
    vi.mocked(compressFiles).mockRejectedValueOnce({ type: 'io_error', path: '/dst', message: 'nope' })
    await startTransferOperation({ ...makeConfig({ operationType: 'compress', compressPassword: 'test-password-1' }) })
    await startTransferOperation({ ...makeConfig({ operationType: 'compress', compressPassword: 'test-password-1' }) })
    const logged = Object.values(sharedLogger).flatMap((fn) => fn.mock.calls)
    expect(logged.length).toBeGreaterThan(0)
    expect(JSON.stringify(logged)).not.toContain('test-password-1')
  })
})

describe('dispatchTransferOperation: compression-level threading', () => {
  // The FE reads `behavior.archiveCompressionLevel` once at dispatch (mocked to 6)
  // and passes it in the operation config for every zip-writing path, so the
  // backend applies the chosen deflate level. Non-archive copies simply ignore it.
  it('passes the compression level to compressFiles', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'compress' }))
    expect(compressFiles).toHaveBeenCalledWith(
      'root',
      ['/src/file.txt'],
      'root',
      '/dst',
      expect.objectContaining({ compressionLevel: 6 }),
      null,
      'user',
    )
  })

  it('passes the compression level to copyBetweenVolumes (copy INTO an archive uses the same level)', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'copy' }))
    expect(copyBetweenVolumes).toHaveBeenCalledWith(
      'root',
      ['/src/file.txt'],
      'root',
      '/dst',
      expect.objectContaining({ compressionLevel: 6 }),
      'user',
    )
  })

  it('passes the compression level to moveBetweenVolumes (move INTO an archive uses the same level)', async () => {
    await dispatchTransferOperation(
      makeConfig({ operationType: 'move', sourceVolumeId: 'mtp-1', destVolumeId: 'root' }),
    )
    expect(moveBetweenVolumes).toHaveBeenCalledWith(
      'mtp-1',
      ['/src/file.txt'],
      'root',
      '/dst',
      expect.objectContaining({ compressionLevel: 6 }),
      'user',
    )
  })
})

it('forwards the explicit filename to the local copy engine', async () => {
  await dispatchTransferOperation(makeConfig({ destinationPath: '/src', destinationName: 'copy.txt' }))
  expect(copyBetweenVolumes).toHaveBeenCalledWith(
    'root',
    ['/src/file.txt'],
    'root',
    '/src',
    expect.objectContaining({ destinationName: 'copy.txt' }),
    'user',
  )
})

it('forwards a Move target name to the local engine', async () => {
  await dispatchTransferOperation(
    makeConfig({ operationType: 'move', destinationPath: '/src', destinationName: 'renamed.txt' }),
  )
  expect(moveBetweenVolumes).toHaveBeenCalledWith(
    'root',
    ['/src/file.txt'],
    'root',
    '/src',
    expect.objectContaining({ destinationName: 'renamed.txt' }),
    'user',
  )
})

it('forwards a Move target name to the volume engine', async () => {
  await dispatchTransferOperation(
    makeConfig({
      operationType: 'move',
      sourceVolumeId: 'mtp-1',
      destinationPath: '/dst',
      destinationName: 'renamed.txt',
    }),
  )
  expect(moveBetweenVolumes).toHaveBeenCalledWith(
    'mtp-1',
    ['/src/file.txt'],
    'root',
    '/dst',
    expect.objectContaining({ destinationName: 'renamed.txt' }),
    'user',
  )
})

describe('dispatchTransferOperation: extra data the destination can’t store (#2325)', () => {
  const sent = () => vi.mocked(moveBetweenVolumes).mock.lastCall?.[4]?.warnedOfLostStreams

  it('tells a move that the person was warned only when they were', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'move', warnedOfLostStreams: true }))
    expect(sent()).toBe(true)
    await dispatchTransferOperation(makeConfig({ operationType: 'move' }))
    expect(sent()).toBe(false)
  })
})

describe('dispatchTransferOperation: a Retry of an agent’s move (#2552)', () => {
  it('tells the backend that an agent started it first', async () => {
    const sent = () => vi.mocked(moveBetweenVolumes).mock.lastCall?.[4]?.firstStartedByAgent
    await dispatchTransferOperation(makeConfig({ operationType: 'move', firstStartedByAgent: true }))
    expect(sent()).toBe(true)
    await dispatchTransferOperation(makeConfig({ operationType: 'move' }))
    expect(sent()).toBe(false)
  })
})

describe('dispatchTransferOperation: a paste of cut files (#2681)', () => {
  it('tells the backend, which goes on from what a stopped one brought', async () => {
    const sent = () => vi.mocked(moveBetweenVolumes).mock.lastCall?.[4]?.pastesCut
    await dispatchTransferOperation(makeConfig({ operationType: 'move', pastesCut: true }))
    expect(sent()).toBe(true)
    await dispatchTransferOperation(makeConfig({ operationType: 'move' }))
    expect(sent()).toBe(false)
  })
})

describe('dispatchTransferOperation: OS junk files (#314)', () => {
  /** The `osJunkFiles` the one command this dispatch reached carried. */
  function sentOsJunk(command: (...args: never[]) => unknown, configIndex: number): unknown {
    const call = vi.mocked(command).mock.calls[0] as unknown[]
    return (call[configIndex] as { osJunkFiles?: unknown }).osJunkFiles
  }

  it('carries the dialog’s answer to a copy, a move, and a compress', async () => {
    await dispatchTransferOperation(makeConfig({ osJunkFiles: 'skip' }))
    expect(sentOsJunk(copyBetweenVolumes, 4)).toBe('skip')
    await dispatchTransferOperation(makeConfig({ operationType: 'move', osJunkFiles: 'skip' }))
    expect(sentOsJunk(moveBetweenVolumes, 4)).toBe('skip')
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', osJunkFiles: 'skip' }))
    expect(sentOsJunk(compressFiles, 4)).toBe('skip')
  })

  it('falls back to the setting when nobody saw the toggle, where “Always ask” includes them', async () => {
    await dispatchTransferOperation(makeConfig())
    expect(sentOsJunk(copyBetweenVolumes, 4)).toBe('include')
  })

  it('never leaves anything out of a rename', async () => {
    await dispatchTransferOperation(
      makeConfig({
        operationType: 'move',
        sourceVolumeId: 's3-acct',
        destVolumeId: 's3-acct',
        sourcePaths: ['/bucket/photos'],
        destinationPath: '/bucket',
        newName: 'pictures',
        osJunkFiles: 'skip',
      }),
    )
    expect(sentOsJunk(renameByMove, 4)).toBe('include')
  })
})

/**
 * `startTransferOperation` is birth for BOTH routes: the progress dialog (which
 * wraps it in the foreground claim) and a start sent straight to the
 * background (which has no dialog at all). So the two things every start owes
 * live here: the MCP round-trip's answer, and one typed error shape.
 */
describe('dispatchTransferOperation: what the queue row names', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('tells a copy which of its sources are files and which folders', async () => {
    await dispatchTransferOperation(makeConfig({ fileCount: 1, folderCount: 2 }))
    expect(vi.mocked(copyBetweenVolumes).mock.calls[0][4]).toMatchObject({ sourceKinds: { files: 1, folders: 2 } })
  })

  it('tells a trash the same, from the delete dialog', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'trash', fileCount: 3, folderCount: 0 }))
    expect(vi.mocked(trashFiles).mock.calls[0][2]).toMatchObject({ sourceKinds: { files: 3, folders: 0 } })
  })

  it('says nothing when the split is unknown, so the row counts items instead', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'move', fileCount: 2 }))
    expect(vi.mocked(moveBetweenVolumes).mock.calls[0][4]?.sourceKinds).toBeUndefined()
  })
})

describe('startTransferOperation', () => {
  it('names the operation and answers the MCP round-trip with its id', async () => {
    const result = await startTransferOperation({ ...makeConfig(), mcpRequestId: 'req-1' })

    expect(result).toEqual({ started: true, operationId: 'op-1' })
    expect(emit).toHaveBeenCalledWith('mcp-response', { requestId: 'req-1', ok: true, operationId: 'op-1' })
  })

  it('stays quiet on MCP when no agent is waiting', async () => {
    await startTransferOperation(makeConfig())

    expect(emit).not.toHaveBeenCalled()
  })

  it('passes a structured backend refusal through, and fails the MCP round-trip', async () => {
    const refusal = Object.assign(new Error('inside'), { type: 'destination_inside_source', path: '/src' })
    vi.mocked(copyBetweenVolumes).mockImplementationOnce(() => Promise.reject(refusal))

    const result = await startTransferOperation({ ...makeConfig(), mcpRequestId: 'req-2' })

    expect(result).toEqual({ started: false, error: refusal })
    expect(emit).toHaveBeenCalledWith('mcp-response', { requestId: 'req-2', ok: false, error: 'inside' })
  })

  it('tells a waiting agent why a share’s folders were refused, in the words a person reads', async () => {
    // A typed refusal arrives as the backend's plain object, not an Error.
    const refusal = {
      type: 'folders_may_be_links',
      path: '/mnt/share/album',
      volumeId: 'smb-1',
      share: 'share',
      why: 'switchedOffForShare',
    }
    vi.mocked(deleteFiles).mockRejectedValueOnce(refusal)
    await startTransferOperation({ ...makeConfig({ operationType: 'delete' }), mcpRequestId: 'req-3' })
    const told = JSON.stringify(vi.mocked(emit).mock.lastCall)
    expect(told).toContain('Folders here may be links to other folders')
    expect(told).toContain('Turn on the direct connection for this share')
  })

  it('wraps an untyped failure as an io_error on the first source', async () => {
    vi.mocked(copyBetweenVolumes).mockImplementationOnce(() => Promise.reject(new Error('kaboom')))

    const result = await startTransferOperation(makeConfig())

    expect(result).toMatchObject({ started: false, error: { type: 'io_error', path: '/src/file.txt' } })
  })
})

describe('"Only some files" (#707)', () => {
  const onlyFiles = { include: ['*.jpg'], exclude: ['*.tmp'] }
  const EXTRACT = { archivePath: '/src/photos.zip', landing: 'loose' } as const

  it('goes with a copy, and is left out of the config when there is none', async () => {
    await dispatchTransferOperation(makeConfig({ onlyFiles }))
    expect(vi.mocked(copyBetweenVolumes).mock.calls[0][4]).toMatchObject({ onlyFiles })
    await dispatchTransferOperation(makeConfig())
    expect(vi.mocked(copyBetweenVolumes).mock.calls[1][4]).not.toHaveProperty('onlyFiles')
  })

  it('never reaches a start that would refuse it', async () => {
    await dispatchTransferOperation(makeConfig({ operationType: 'move', onlyFiles }))
    await dispatchTransferOperation(makeConfig({ operationType: 'compress', onlyFiles }))
    await dispatchTransferOperation(makeConfig({ extract: EXTRACT, onlyFiles }))
    const sent = [moveBetweenVolumes, compressFiles, extractArchive].map((start) => {
      expect(start).toHaveBeenCalledOnce()
      return vi.mocked(start).mock.calls[0]
    })
    expect(JSON.stringify(sent)).not.toContain('onlyFiles')
  })
})
