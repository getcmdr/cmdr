/**
 * Birth: turning a confirmed transfer into a named backend operation.
 *
 * One call, one operation. Everything about WHICH command a copy, move,
 * compress, delete, trash, or Change attributes routes to lives here, and nothing about what
 * happens afterwards does: the moment the backend answers with an `operationId`,
 * the operation is something a session watches and a view renders
 * (`../operation-session/CLAUDE.md`).
 *
 * It reads three settings once, at dispatch, rather than reactively: an
 * operation is configured when it starts, and a slider moved mid-copy must not
 * change what the running transfer is doing.
 */

import { mayAskFinderUnprompted } from '../delete/ask-finder'
import {
  compressFiles,
  copyBetweenVolumes,
  deleteFiles,
  extractArchive,
  moveBetweenVolumes,
  renameByMove,
  trashFiles,
  changeAttributes,
  startTagRename,
  DEFAULT_VOLUME_ID,
  type Initiator,
} from '#lib/tauri-commands/index.js'
import { emit } from '@tauri-apps/api/event'
import type { ConflictResolution, TransferOperationType, WriteOperationError } from '#lib/file-explorer/types.js'
import type { ExtractStart } from './extract-types'
import { getSetting } from '#lib/settings/index.js'
import type {
  AttributeChangeRequest,
  ItemKinds,
  NameFilter,
  OsJunkFiles,
  SpaceShortfall,
  TagRenameRequest,
} from '#lib/ipc/bindings.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { plainText } from '#lib/utils/plain-text.js'
import { pluralize } from '#lib/utils/pluralize.js'
import { getUserFriendlyMessage } from './transfer-error-messages'
import { logLevelFor } from './transfer-error-log-level'
import { writeErrorForLog } from './write-error-for-log'
import { OS_JUNK_FILES_SETTING, defaultOsJunkFiles } from './os-junk-files'

const log = getAppLogger('transferProgress')

/** Everything the backend needs to start this operation. Captured at the moment
 *  the user confirmed, and never re-read afterwards. */
export interface TransferDispatchConfig {
  operationType: TransferOperationType
  sourcePaths: string[]
  /** Destination path (not applicable for delete/trash). */
  destinationPath?: string
  /** Explicit leaf name for a single copy or move. */
  destinationName?: string
  /** Preview scan ID from `TransferDialog` (for reusing scan results), or null. */
  previewId: string | null
  /** Source volume ID (like "root", "mtp-336592896:65537"). */
  sourceVolumeId: string
  /** Destination volume ID (not applicable for delete/trash). */
  destVolumeId?: string
  /** Conflict resolution policy from `TransferDialog` (not applicable for delete/trash). */
  conflictResolution?: ConflictResolution
  /** Source filenames known to conflict at dest (forwarded so the BE bulk-skips them under `Skip all`). */
  preKnownConflicts?: string[]
  /** Copy, move, compress: whether to leave OS junk files out, as the dialog's toggle
   *  said. Absent (nobody saw the toggle), the `fileOperations.osJunkFiles` default
   *  decides (`os-junk-files.ts`). */
  osJunkFiles?: OsJunkFiles
  /** A plain copy only: the files to take along, by name ("Only some files"). ❗ The backend refuses
   *  one on any other start, so no other call below gets it. */
  onlyFiles?: NameFilter
  /** Move only: the person confirmed with the line about what the move loses on screen. Absent, the
   *  backend keeps every original that would lose extra data at the destination. */
  warnedOfLostStreams?: boolean
  /** Move only: a Retry of a move that an agent started. The backend then asks about undated originals
   *  whatever the setting says. */
  firstStartedByAgent?: boolean
  /** Move only: ⌘V of cut files. After a stopped one, the backend goes on from what that brought. */
  pastesCut?: boolean
  /** Copy only: `proceed` when the person chose "Copy anyway" after a space shortfall. */
  spaceShortfall?: SpaceShortfall
  /** Compress only: the password the new zip is locked with; absent means unencrypted.
   *  ❌ Never logged, stored, or copied into retry props (`retryPropsFrom`). It's read
   *  once, here, and handed to the IPC call. */
  compressPassword?: string
  /** Compress only: a 7z's header encryption (the filenames hide too). Only sent as `true`, with a password. */
  compressEncryptFilenames?: boolean
  /** Compress only: the originals go once the archive is in place (`compress-move-sources.ts`). */
  compressMovesSources?: boolean
  /** A copy that EXTRACTS this one archive. ❗ While it's set, the start is `extractArchive`, on a
   *  retry and a password re-dispatch too; `sourcePaths` only names the archive for the log. */
  extract?: ExtractStart
  /** Delete and trash: the compress whose originals these are. The backend keeps the ones that
   *  changed since it packed them. */
  packedBy?: string
  /** Per-item sizes for trash progress (from scan or drive index). */
  itemSizes?: number[]
  /** Who triggered this operation: `user` for a person's own action, `aiClient` or `agent` for a
   *  tool's, whoever confirmed it. Drives the operation-log provenance, so it has no default. */
  initiator: Initiator
  /** Rename mode: a move of the ONE source into `destinationPath` under this name
   *  (F2 on a big S3 folder, confirmed in the Move dialog). */
  newName?: string
  /** Top-level files among `sourcePaths`, as the pane saw them. With `folderCount`,
   *  it lets the queue row say "2 folders and 1 file"; absent, it says "3 items". */
  fileCount?: number
  /** Top-level folders among `sourcePaths`. See `fileCount`. */
  folderCount?: number
  /** Change attributes only: what the person touched in the dialog, applied per item in Rust. */
  attributesChange?: AttributeChangeRequest
  /** Tag rename only: the rename and where it looks, found and applied in Rust. */
  tagRename?: TagRenameRequest
  /** Trash only: `true` from the person's "Ask Finder to delete" click. Absent, the
   *  `fileOperations.trashThroughFinder` setting decides (`ask-finder.ts`). */
  askFinderToTrash?: boolean
  /** `true` from the person's "Go on anyway" where nobody can tell a share's links from its folders. */
  acceptHiddenLinks?: boolean
}

/** The sources split by kind for the backend's queue summary, when the caller knew. */
function sourceKindsOf(config: TransferDispatchConfig): ItemKinds | undefined {
  if (config.fileCount === undefined || config.folderCount === undefined) return undefined
  return { files: config.fileCount, folders: config.folderCount }
}

export interface TransferStartConfig extends TransferDispatchConfig {
  /** The MCP round-trip request id, present only for an operation an agent
   *  started (`crates/cmdr-tools/src/actions/file_ops.rs`), which waits for the spawned id. */
  mcpRequestId?: string
}

/**
 * Tells the agent waiting on a start (`mcpRequestId`) that the answer is coming,
 * slowly on purpose: the press is waiting up to `holdMs` on something it must
 * know before it may start anything (a cloud folder's walk deciding trash versus
 * delete). The round-trip moves its deadline out by that much (`mcp_round_trip_parsed`
 * in `crates/cmdr-tools/src/actions/mod.rs`), and the start still answers the moment it can.
 */
export function holdOperationStartReply(mcpRequestId: string, holdMs: number): void {
  void emit('mcp-response', { requestId: mcpRequestId, holdMs })
}

/** Answers the agent waiting on `mcpRequestId` with the operation it can now follow (`queue`, `await
 *  operation_complete`). Fire-and-forget: the operation runs regardless. */
export function answerOperationStarted(mcpRequestId: string, operationId: string): void {
  void emit('mcp-response', { requestId: mcpRequestId, ok: true, operationId })
}

/** Answers the agent waiting on `mcpRequestId` that nothing started, and why. */
export function answerOperationRefused(
  mcpRequestId: string,
  error: unknown,
  operationType: TransferOperationType,
): void {
  void emit('mcp-response', { requestId: mcpRequestId, ok: false, error: whyForAgent(error, operationType) })
}

/** What the waiting agent hears about a start that was refused: the words a person would read. */
function whyForAgent(err: unknown, operationType: TransferOperationType): string {
  if (err instanceof Error) return err.message
  if (typeof err !== 'object' || err === null || !('type' in err)) return String(err)
  const { title, message, suggestion } = getUserFriendlyMessage(err as WriteOperationError, operationType)
  return [title, message, suggestion].map(plainText).join(' | ')
}

/** How a start ended: named, or refused before it ever ran. */
export type TransferStartResult =
  | { started: true; operationId: string }
  | { started: false; error: WriteOperationError }

/**
 * Birth, as every route takes it: dispatch, answer the MCP round-trip, and hand
 * back either the operation's id or ONE typed error. The progress dialog wraps
 * this in its foreground claim; a start sent straight to the background calls it
 * bare (`../../file-explorer/pane/file-operations/background-operations.svelte.ts`). Never
 * rejects.
 */
export async function startTransferOperation(config: TransferStartConfig): Promise<TransferStartResult> {
  log.info('Starting {op} operation: {sourceCount} {sourcesNoun}', {
    op: config.operationType,
    sourceCount: config.sourcePaths.length,
    sourcesNoun: pluralize(config.sourcePaths.length, 'source'),
  })
  try {
    const { operationId } = await dispatchTransferOperation(config)
    log.info('{op} operation started with operationId: {operationId}', { op: config.operationType, operationId })
    if (config.mcpRequestId) answerOperationStarted(config.mcpRequestId, operationId)
    return { started: true, operationId }
  } catch (err: unknown) {
    // The op never spawned, so the round-trip fails with no operationId.
    if (config.mcpRequestId) answerOperationRefused(config.mcpRequestId, err, config.operationType)
    // Tauri commands reject with a structured `WriteOperationError` on a
    // validation failure (like `destination_inside_source`); pass it through so
    // the error dialog can speak to the specific case.
    const typed = typeof err === 'object' && err !== null && 'type' in err
    const error: WriteOperationError = typed
      ? (err as WriteOperationError)
      : {
          type: 'io_error',
          path: config.sourcePaths[0] ?? '',
          message: `Failed to start ${config.operationType}: ${String(err)}`,
        }
    // The ONE log line for a refused start (the error dialog's opener logs
    // nothing more): an expected refusal at warn, so it never auto-sends a
    // report; a `serious` kind, or a rejection that isn't typed at all, at error.
    if (typed && logLevelFor(error) === 'warn') {
      // Without the OS's words, which the backend's line marks (`writeErrorForLog`).
      log.warn('Failed to start {op} operation: {error}', { op: config.operationType, error: writeErrorForLog(error) })
    } else {
      log.error('Failed to start {op} operation: {error}', { op: config.operationType, error: err })
    }
    return { started: false, error }
  }
}

/** The toggle's answer, or for a confirm nobody saw, the setting's default. A rename leaves
 *  nothing out, whatever the default: it's the same items under a new name. */
function resolveOsJunkFiles(config: TransferDispatchConfig): OsJunkFiles {
  if (config.newName !== undefined) return 'include'
  return config.osJunkFiles ?? defaultOsJunkFiles(getSetting(OS_JUNK_FILES_SETTING))
}

/** Trash, delete, Change attributes, and a tag rename: operations on the sources themselves, with no destination. `null` for the rest. */
function startInPlaceOperation(
  config: TransferDispatchConfig,
  progressIntervalMs: number,
  sourceKinds: ItemKinds | undefined,
): Promise<{ operationId: string }> | null {
  if (config.operationType === 'trash') {
    return trashFiles(
      config.sourcePaths,
      config.itemSizes,
      {
        progressIntervalMs,
        previewId: config.previewId,
        sourceKinds,
        askFinderToTrash: config.askFinderToTrash ?? mayAskFinderUnprompted(),
        packedBy: config.packedBy,
      },
      config.initiator,
    )
  }
  if (config.operationType === 'attributes') {
    if (!config.attributesChange) return Promise.reject(new Error('a Change attributes start carries no change'))
    return changeAttributes(
      config.sourceVolumeId,
      config.sourcePaths,
      config.attributesChange,
      progressIntervalMs,
      config.initiator,
    )
  }
  if (config.operationType === 'tag') {
    if (!config.tagRename) return Promise.reject(new Error('a tag rename start carries no rename'))
    return startTagRename(config.sourceVolumeId, config.tagRename, progressIntervalMs, config.initiator)
  }
  if (config.operationType === 'delete') {
    return deleteFiles(
      config.sourcePaths,
      {
        progressIntervalMs,
        previewId: config.previewId,
        sourceKinds,
        packedBy: config.packedBy,
        acceptHiddenLinks: config.acceptHiddenLinks,
      },
      config.sourceVolumeId,
      config.initiator,
    )
  }
  return null
}

/** Starts the operation and resolves with the id the backend gave it. Rejects
 *  with the backend's structured `WriteOperationError` on a validation failure. */
export function dispatchTransferOperation(config: TransferDispatchConfig): Promise<{ operationId: string }> {
  const progressIntervalMs = getSetting('fileOperations.progressUpdateInterval')
  const maxConflictsToShow = getSetting('fileOperations.maxConflictsToShow')
  // Threaded into every zip-writing path (Compress, and copy/move INTO an
  // archive); the backend clamps it to 1..=9 and ignores it for non-archive
  // copies.
  const compressionLevel = getSetting('behavior.archiveCompressionLevel')
  const osJunkFiles = resolveOsJunkFiles(config)
  const sourceKinds = sourceKindsOf(config)

  const inPlace = startInPlaceOperation(config, progressIntervalMs, sourceKinds)
  if (inPlace) return inPlace
  if (config.operationType === 'move') {
    const volumeMoveConfig = {
      destinationName: config.destinationName,
      conflictResolution: config.conflictResolution ?? 'stop',
      progressIntervalMs,
      maxConflictsToShow,
      previewId: config.previewId,
      preKnownConflicts: config.preKnownConflicts ?? [],
      compressionLevel,
      sourceKinds,
      osJunkFiles,
      warnedOfLostStreams: config.warnedOfLostStreams ?? false,
      firstStartedByAgent: config.firstStartedByAgent ?? false,
      pastesCut: config.pastesCut ?? false,
      acceptHiddenLinks: config.acceptHiddenLinks,
    }
    // A rename that copies, confirmed in the Move dialog: one source, one volume.
    if (config.newName !== undefined) {
      return renameByMove(
        config.sourceVolumeId,
        config.sourcePaths[0] ?? '',
        config.destinationPath ?? '',
        config.newName,
        volumeMoveConfig,
        config.initiator,
      )
    }
    // The one move door: the backend picks the route (the local engine for a local move,
    // same-volume, cross-volume, both directions across a `.zip`), so nothing here asks which.
    return moveBetweenVolumes(
      config.sourceVolumeId,
      config.sourcePaths,
      config.destVolumeId ?? DEFAULT_VOLUME_ID,
      config.destinationPath ?? '',
      volumeMoveConfig,
      config.initiator,
    )
  }
  if (config.operationType === 'compress') {
    return dispatchCompress(config, progressIntervalMs, maxConflictsToShow, compressionLevel, osJunkFiles)
  }
  return dispatchCopy(config, progressIntervalMs, maxConflictsToShow, compressionLevel, sourceKinds, osJunkFiles)
}

/** Copy: via `copyBetweenVolumes`, where the backend optimizes local-to-local. An EXTRACT is a copy
 *  too, told apart by `config.extract` alone: it goes to `extractArchive` with the same config. */
function dispatchCopy(
  config: TransferDispatchConfig,
  progressIntervalMs: number,
  maxConflictsToShow: number,
  compressionLevel: number,
  sourceKinds: ItemKinds | undefined,
  osJunkFiles: OsJunkFiles,
): Promise<{ operationId: string }> {
  const destVolumeId = config.destVolumeId ?? DEFAULT_VOLUME_ID
  const destinationPath = config.destinationPath ?? ''
  const copyConfig = {
    conflictResolution: config.conflictResolution ?? 'stop',
    progressIntervalMs,
    maxConflictsToShow,
    previewId: config.previewId,
    preKnownConflicts: config.preKnownConflicts ?? [],
    compressionLevel,
    destinationName: config.destinationName,
    spaceShortfall: config.spaceShortfall ?? 'refuse',
    sourceKinds,
    osJunkFiles,
    acceptHiddenLinks: config.acceptHiddenLinks,
  }
  if (config.extract) {
    const { archivePath, landing } = config.extract
    return extractArchive(
      config.sourceVolumeId,
      archivePath,
      destVolumeId,
      destinationPath,
      landing,
      copyConfig,
      config.initiator,
    )
  }
  return copyBetweenVolumes(
    config.sourceVolumeId,
    config.sourcePaths,
    destVolumeId,
    destinationPath,
    config.onlyFiles ? { ...copyConfig, onlyFiles: config.onlyFiles } : copyConfig,
    config.initiator,
  )
}

/**
 * Compress: pack the sources into a NEW zip or 7z at the target (the name's suffix picks
 * the format; the backend decides, there is no format argument). One command handles
 * local and (later) remote sources; the backend seeds a valid empty archive then packs.
 * The inner-conflict policy is moot (a fresh zip has no entries and two sources
 * in one folder can't share a name), so `overwrite` is a safe constant; an
 * existing target FILE was already resolved in the dialog. A compress that MOVES
 * its sources asks for `rename` instead: two same-named sources (a search
 * result's) then both go in, so no original it removes is missing from the archive.
 */
function dispatchCompress(
  config: TransferDispatchConfig,
  progressIntervalMs: number,
  maxConflictsToShow: number,
  compressionLevel: number,
  osJunkFiles: OsJunkFiles,
): Promise<{ operationId: string }> {
  return compressFiles(
    config.sourceVolumeId,
    config.sourcePaths,
    config.destVolumeId ?? DEFAULT_VOLUME_ID,
    config.destinationPath ?? '',
    {
      conflictResolution: config.compressMovesSources ? 'rename' : 'overwrite',
      progressIntervalMs,
      maxConflictsToShow,
      previewId: config.previewId,
      compressionLevel,
      osJunkFiles,
      rememberOriginals: config.compressMovesSources ?? false,
      acceptHiddenLinks: config.acceptHiddenLinks,
    },
    config.compressPassword
      ? { password: config.compressPassword, ...(config.compressEncryptFilenames ? { encryptFilenames: true } : {}) }
      : null,
    config.initiator,
  )
}
