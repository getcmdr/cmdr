/**
 * "Move into the archive": a compress that removes its originals once the
 * archive is in place. `file-operations/transfer/DETAILS.md` § "Move into the
 * archive" has the why.
 *
 * The removal is the ORDINARY delete flow, run after the compress, ❌ never a
 * delete inside it: the trash where the source pane has one (in the background,
 * as the delete dialog's F2 starts it, so its Undo toast follows), else the
 * delete confirmation in permanent mode, which always asks. Whatever decides a
 * delete's mode decides this one's too.
 *
 * The originals go only when:
 *
 * - the compress COMPLETED: the backend publishes the archive only after reading
 *   it back (`crates/cmdr-operations/src/archive_edit/fresh_validate.rs`), so a
 *   completion is a written, checked archive. A cancel, an error, or a closed
 *   window never reaches here, and every one of those keeps the originals.
 * - Cmdr can open the archive. One the person had made anyway wasn't read back in full, so
 *   nothing vouches for what's in it.
 * - nothing was left out: a skipped link or special file isn't in the archive,
 *   so its original must stay, and with it every other one (half a selection
 *   gone is harder to reason about than all of it kept).
 */

import { lastName } from '#lib/path/grammar.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import {
  summarizeDeleteItems,
  type CloudOnlineOnlyExtent,
  type DeleteItems,
} from '#lib/file-operations/delete/delete-dialog-utils.js'
import { paneOffersTrash } from './trash-availability'
import { NO_ONLINE_ONLY } from './cloud-trash-routing'
import { pathCrossesArchiveBoundary } from '../volume/archive-paths'
import type { VolumeInfo } from '../../types'
import type { DeleteDialogPropsData, TransferCompletePayload, TransferProgressPropsData } from '../dialogs/dialog-props'

const log = getAppLogger('fileExplorer')

/** Why a moving compress kept its originals. */
export type KeptOriginals =
  /** `skipped` entries (links, special files) never went into the archive. */
  | { kind: 'keep'; reason: 'leftOut'; skipped: number }
  /** Cmdr can't open the archive, so it never read the originals back out of it. */
  | { kind: 'keep'; reason: 'cannotOpen' }
  /** The archive landed, but its flush to the disk wasn't confirmed. A compress ends as an
   *  error there today (`fresh_pipeline.rs`), so this holds only if it ever completes instead. */
  | { kind: 'keep'; reason: 'notConfirmedOnDisk' }

/** What a finished compress owes its originals. */
export type CompressedSourcesFate = { kind: 'untouched' } | { kind: 'remove' } | KeptOriginals

/** The cloud-storage answer `trashRoutingForPaths` gives (`cloud-trash-routing.ts`). */
export interface CloudRouting {
  onlineOnly: CloudOnlineOnlyExtent | null
  folderMayHoldOnlineOnly: boolean
}

export interface CompressMoveDeps {
  getVolumes: () => readonly VolumeInfo[]
  /** Whether Delete may use the trash at all, as Settings says. Off, the originals take the
   *  delete confirmation, which opens permanent for the same reason F8's does. */
  usesTrash: () => boolean
  /** Whether trashing these would download online-only cloud files first. */
  cloudRouting: (paths: string[]) => Promise<CloudRouting>
  /** Top-level kinds, index-aligned: `true` folder, `false` file, `null` unknown. */
  statKinds: (paths: string[]) => Promise<(boolean | null)[]>
  /** Starts a trash in the background, as the delete dialog's F2 does. */
  startTrash: (props: TransferProgressPropsData) => void
  /** Opens the delete confirmation. */
  confirmDelete: (props: DeleteDialogPropsData) => void
  /** Says the originals stayed, and why. */
  keptOriginals: (kept: KeptOriginals) => void
}

/** Pure: whether a completed operation's originals go, stay, or were never in question. */
export function compressedSourcesFate(
  props: Pick<TransferProgressPropsData, 'operationType' | 'compressMovesSources'>,
  payload: Pick<
    TransferCompletePayload,
    'filesSkipped' | 'topLevelSkipped' | 'durabilityUnconfirmed' | 'askedAboutArchive'
  >,
): CompressedSourcesFate {
  if (props.operationType !== 'compress' || props.compressMovesSources !== true) return { kind: 'untouched' }
  const topLevel = payload.topLevelSkipped
  const skipped = Math.max(payload.filesSkipped, topLevel ? topLevel.files + topLevel.folders : 0)
  if (skipped > 0) return { kind: 'keep', reason: 'leftOut', skipped }
  // ❗ The backend keeps no record of such a compress either, so a delete that named it would keep
  // them all (`crates/cmdr-operations/src/archive_edit/fresh_compress.rs`).
  if (payload.askedAboutArchive?.kind === 'madeAnyway') return { kind: 'keep', reason: 'cannotOpen' }
  if (payload.durabilityUnconfirmed) return { kind: 'keep', reason: 'notConfirmedOnDisk' }
  return { kind: 'remove' }
}

/**
 * Runs after a compress completed: removes its originals through the ordinary
 * delete flow, or keeps them and says why. A no-op for any other operation.
 * `operationId` is the compress's own: the delete or trash names it, and the backend
 * keeps every original that changed since that compress read it
 * (`packed_sweep.rs` and `packed_trash.rs` in `crates/cmdr-operations/src/delete/`).
 */
export async function removeCompressedSources(
  props: TransferProgressPropsData,
  payload: TransferCompletePayload,
  operationId: string | null,
  deps: CompressMoveDeps,
): Promise<void> {
  const fate = compressedSourcesFate(props, payload)
  if (fate.kind === 'untouched') return
  if (fate.kind === 'keep') {
    log.info('Compress kept its originals: {reason}', { reason: fate.reason })
    deps.keptOriginals(fate)
    return
  }

  // ❗ Never absent, even without an id: a delete or trash that names no compress takes whatever is
  // there now, and one that names an unknown one keeps everything.
  const packedBy = operationId ?? ''
  const { sourcePaths, sourceFolderPath, sourceVolumeId, sourcePaneSide, initiator } = props
  // The person may have settled for a zip under another name.
  const archivePath =
    payload.askedAboutArchive?.kind === 'madeZip' ? payload.askedAboutArchive.path : props.destinationPath
  // Inside an archive there's no trash, so nothing to ask, as for F8.
  const isArchive = pathCrossesArchiveBoundary(sourceFolderPath)
  const cloud = isArchive ? NO_ONLINE_ONLY : await deps.cloudRouting(sourcePaths)
  // `paneOffersTrash` answers CAN it; online-only content is the delete flow's own
  // reason to go permanent, laid on top, exactly as F8 does it.
  const supportsTrash =
    cloud.onlineOnly === null && paneOffersTrash(sourceVolumeId, sourceFolderPath, deps.getVolumes())

  if (supportsTrash && !cloud.folderMayHoldOnlineOnly && deps.usesTrash()) {
    deps.startTrash({
      operationType: 'trash',
      sourcePaths,
      sourceFolderPath,
      sourcePaneSide,
      previewId: null,
      sourceVolumeId,
      ...(props.fileCount !== undefined && props.folderCount !== undefined
        ? { fileCount: props.fileCount, folderCount: props.folderCount }
        : {}),
      initiator,
      // A trash creates nothing, so there is never a copy to name.
      duplicateFollowUp: 'nothing',
      startInBackground: true,
      packedBy,
    })
    return
  }

  // Everything else asks: a permanent delete always does, a folder that may hold
  // online-only files is the dialog's own scan to settle, and with the trash turned
  // off the confirmation's own door makes it permanent and says why.
  const kinds = await deps.statKinds(sourcePaths).catch((error: unknown) => {
    log.warn('statPathsKinds threw; the delete dialog lists the originals as files. error={error}', { error })
    return sourcePaths.map(() => null)
  })
  deps.confirmDelete({
    sourcePaneSide,
    items: originalsToConfirm(props, kinds),
    sourcePaths,
    sourceFolderPath,
    isPermanent: !supportsTrash,
    supportsTrash,
    isArchive,
    cloudOnlineOnly: cloud.onlineOnly,
    cloudFolderMayHoldOnlineOnly: cloud.folderMayHoldOnlineOnly,
    isFromCursor: false,
    sourceVolumeId,
    initiator,
    // The compress may end minutes after its confirm, under someone typing elsewhere: a
    // stray Enter must never answer a permanent delete.
    opensOnItsOwn: true,
    packedBy,
    ...(archivePath ? { archiveName: lastName(archivePath) } : {}),
  })
}

/**
 * The originals as the delete confirmation lists them. A server's or a phone's paths have no
 * kind the Mac can stat (`null`), so there the counts come from the compress, which knew them
 * from the listing: "Delete 2 files" over two folders would undersell a permanent delete.
 */
function originalsToConfirm(
  { sourcePaths, fileCount, folderCount }: TransferProgressPropsData,
  kinds: readonly (boolean | null)[],
): DeleteItems {
  const counts =
    kinds.includes(null) &&
    fileCount !== undefined &&
    folderCount !== undefined &&
    fileCount + folderCount === sourcePaths.length
      ? { fileCount, folderCount }
      : null
  const items = summarizeDeleteItems(
    sourcePaths.map((path, index) => ({
      name: lastName(path),
      isDirectory: kinds[index] ?? counts?.fileCount === 0,
      isSymlink: false,
    })),
  )
  return { ...items, ...counts }
}

/** How a toast saying that originals stayed is raised, whichever step kept them. */
export const KEPT_ORIGINALS_TOAST = { level: 'warn', timeoutMs: 10000 } as const

/** Why a moving compress kept its originals, as its warning toast says it. */
export function keptOriginalsMessage(kept: KeptOriginals): string {
  switch (kept.reason) {
    case 'leftOut':
      return tString('fileOperations.compressMove.keptLeftOut', {
        countText: formatNumber(kept.skipped),
        count: kept.skipped,
      })
    case 'cannotOpen':
      return tString('fileOperations.compressMove.keptCannotOpen')
    case 'notConfirmedOnDisk':
      return tString('fileOperations.compressMove.keptNotConfirmed')
  }
}
