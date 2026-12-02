// Media-index (image-ML) commands and event listeners.

import {
  commands,
  events,
  type ClipModelStatus,
  type CoveredCount,
  type FileIndexState,
  type FileIndexStatus,
  type FolderCoverage,
  type MediaEnrichProgressEvent,
  type MediaEnrichTerminalEvent,
  type MediaEnrichTerminalReason,
  type MediaIndexVolumeState,
  type OcrHit,
  type ReclaimPreview,
  type ReclaimResult,
  type SemanticHit,
  type SimilarImage,
} from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'

export type {
  ClipModelStatus,
  CoveredCount,
  FileIndexState,
  FileIndexStatus,
  FolderCoverage,
  MediaEnrichProgressEvent,
  MediaEnrichTerminalEvent,
  MediaEnrichTerminalReason,
  MediaIndexVolumeState,
  OcrHit,
  ReclaimPreview,
  ReclaimResult,
  SemanticHit,
  SimilarImage,
}

export const onMediaEnrichProgress = listenEvent(() => events.mediaEnrichProgress)

export const onMediaEnrichTerminal = listenEvent(() => events.mediaEnrichTerminal)

export async function mediaIndexSearchOcr(
  volumeId: string,
  query: string,
  limit: number | null = null,
): Promise<OcrHit[]> {
  const res = await commands.mediaIndexSearchOcr(volumeId, query, limit)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export const mediaIndexVolumeState = unwrapIpc(() => commands.mediaIndexVolumeState)

export async function mediaIndexFileStatus(volumeId: string, paths: string[]): Promise<FileIndexStatus[]> {
  if (paths.length === 0) return []
  const res = await commands.mediaIndexFileStatus(volumeId, paths)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export async function mediaIndexFolderCoverage(volumeId: string, folderPaths: string[]): Promise<FolderCoverage[]> {
  if (folderPaths.length === 0) return []
  const res = await commands.mediaIndexFolderCoverage(volumeId, folderPaths)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

/**
 * Every minted token MUST later be dropped via {@link mediaIndexDropThumbnailTokens}
 * so the backend token map does not leak path mappings.
 */
export const mediaIndexThumbnailToken = unwrapIpc(() => commands.mediaIndexThumbnailToken)

/** Drop `cmdr-media://` thumbnail tokens once the grid no longer shows them. Best-effort. */
export async function mediaIndexDropThumbnailTokens(tokens: string[]): Promise<void> {
  if (tokens.length === 0) return
  await commands.mediaIndexDropThumbnailTokens(tokens)
}

export const mediaIndexSetNetworkVolumeEnabled = forwardIpc(() => commands.mediaIndexSetNetworkVolumeEnabled)

export const mediaIndexSetAlwaysIndexVolume = forwardIpc(() => commands.mediaIndexSetAlwaysIndexVolume)

export const mediaIndexSetAlwaysIndexFolder = forwardIpc(() => commands.mediaIndexSetAlwaysIndexFolder)

export const mediaIndexSetScope = forwardIpc(() => commands.mediaIndexSetScope)

export const mediaIndexSetExcludedFolder = forwardIpc(() => commands.mediaIndexSetExcludedFolder)

export const setImageImportanceThreshold = forwardIpc(() => commands.mediaIndexSetImportanceThreshold)

export const setImageParallelism = forwardIpc(() => commands.mediaIndexSetParallelism)

export const getMediaIndexMaxParallelism = forwardIpc(() => commands.mediaIndexMaxParallelism)

export const mediaIndexCoveredCount = unwrapIpc(() => commands.mediaIndexCoveredCount)

export const mediaIndexReclaimPreview = unwrapIpc(() => commands.mediaIndexReclaimPreview)

export const mediaIndexPruneBelowThreshold = unwrapIpc(() => commands.mediaIndexPruneBelowThreshold)

export async function mediaIndexFindSimilar(
  volumeId: string,
  sourcePath: string,
  limit: number | null = null,
): Promise<SimilarImage[]> {
  const res = await commands.mediaIndexFindSimilar(volumeId, sourcePath, limit)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export async function mediaIndexSearchSemantic(
  volumeId: string,
  query: string,
  limit: number | null = null,
): Promise<SemanticHit[]> {
  const res = await commands.mediaIndexSearchSemantic(volumeId, query, limit)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

export const mediaIndexSetSemanticSearchEnabled = forwardIpc(() => commands.mediaIndexSetSemanticSearchEnabled)

export const mediaIndexDeleteClipModel = unwrapVoidIpc(() => commands.mediaIndexDeleteClipModel)

export const mediaIndexClipModelStatus = unwrapIpc(() => commands.mediaIndexClipModelStatus)

export const mediaIndexDownloadClipModel = unwrapVoidIpc(() => commands.mediaIndexDownloadClipModel)
