// File viewer session commands (open, seek, search, close)

import type { UnlistenFn } from '@tauri-apps/api/event'
import type { Window } from '@tauri-apps/api/window'

import {
  commands,
  events,
  type ByteQuery,
  type ByteQueryProblem,
  type ByteSearchPoll,
  type ByteSearchStart,
  type ChunkEnd,
  type FileEncoding,
  type LineChunk,
  type MediaDimensions,
  type OpenReason,
  type RangeEnd,
  type RowText,
  type ViewerMediaLoad,
  type SavedAs,
  type SearchMatch as ViewerSearchMatch,
  type SearchMode as ViewerSearchMode,
  type SearchPollResult,
  type SearchStatus as ViewerSearchStatus,
  type TotalRows,
  type ViewerCanStep,
  type ViewerCloudDownload,
  type ViewerContentKind,
  type ViewerError,
  type ViewerPullProgress,
  type ViewerRow,
  type ViewerStepDirection,
  type ViewerStepError,
} from '#lib/ipc/bindings.js'
import { forwardIpc, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import { popContextMenu } from './in-page-menus'

export type {
  ByteQuery,
  ByteQueryProblem,
  ByteSearchPoll,
  ByteSearchStart,
  ChunkEnd,
  FileEncoding,
  LineChunk,
  MediaDimensions,
  RangeEnd,
  RowText,
  SavedAs,
  SearchPollResult,
  TotalRows,
  ViewerCanStep,
  ViewerCloudDownload,
  ViewerContentKind,
  ViewerError,
  ViewerPullProgress,
  ViewerRow,
  ViewerSearchMatch,
  ViewerSearchMode,
  ViewerSearchStatus,
  ViewerStepDirection,
  ViewerStepError,
}

/**
 * Listens for `viewer-pull-progress` on ONE viewer window: how far that window's open
 * has pulled its file into a preview temp (a file on a phone or server, a zip entry).
 * Scoped to `window` because the backend emits to the window's label; a global
 * listener would hear every viewer's pull.
 */
export function onViewerPullProgress(
  window: Window,
  handler: (progress: ViewerPullProgress) => void,
): Promise<UnlistenFn> {
  return events.viewerPullProgress(window).listen((event) => {
    handler(event.payload)
  })
}

/**
 * Listens for `viewer-cloud-download` on ONE viewer window: its file is only in the cloud,
 * so the open waits, with no deadline, while the provider downloads it (getcmdr/cmdr#1934).
 * Heard once, as the wait starts; `provider` names who holds the file, or is `null`.
 */
export function onViewerCloudDownload(
  window: Window,
  handler: (news: ViewerCloudDownload) => void,
): Promise<UnlistenFn> {
  return events.viewerCloudDownload(window).listen((event) => {
    handler(event.payload)
  })
}

/**
 * Listens for `viewer-media-load` on ONE viewer window: how the `cmdr-media://` request
 * for a picture or PDF on a volume is going, which `<img>` and `<embed>` won't say.
 */
export function onViewerMediaLoad(window: Window, handler: (load: ViewerMediaLoad) => void): Promise<UnlistenFn> {
  return events.viewerMediaLoad(window).listen((event) => {
    handler(event.payload)
  })
}

/** Backend capabilities. */
export interface BackendCapabilities {
  supportsLineSeek: boolean
  supportsByteSeek: boolean
  supportsFractionSeek: boolean
  knowsTotalLines: boolean
}

/** Result from opening a viewer session. */
export interface ViewerOpenResult {
  sessionId: string
  fileName: string
  totalBytes: number
  /** Physical LINES, when the backend knows them. ❌ Never a row coordinate. */
  totalLines: number | null
  /**
   * The file's ROW count. `initialLines.totalRows` carries the same number plus whether
   * it's counted or sampled, which is what the frontend actually reads.
   */
  estimatedTotalRows: number
  backendType: 'fullLoad' | 'byteSeek' | 'lineIndex'
  capabilities: BackendCapabilities
  initialLines: LineChunk
  /** Whether background indexing is in progress */
  isIndexing: boolean
  /** Auto-detected encoding (also the initial picker selection). */
  encoding: FileEncoding
  /**
   * Detected content kind. `text` flows through the line pipeline (the fields above
   * are populated); `image` / `pdf` render inline from `mediaToken` and leave the
   * text fields empty.
   */
  kind: ViewerContentKind
  /**
   * Present only for media kinds (`image` / `pdf`): the unguessable token the FE puts
   * in the `cmdr-media://localhost/<token>` URL. `null` for text.
   */
  mediaToken: string | null
  /**
   * Image pixel dimensions, header-only and best-effort. Set only for some raster
   * images; `null` for HEIC, SVG, PDF, text, or on any read error.
   */
  mediaDimensions: MediaDimensions | null
  /** The media request reads from a volume: follow it through `onViewerMediaLoad`. */
  mediaFromVolume: boolean
}

/** Current status of a viewer session. */
export interface ViewerSessionStatus {
  backendType: 'fullLoad' | 'byteSeek' | 'lineIndex'
  isIndexing: boolean
  /** Rows, and whether that is a count or an estimate. The scroll coordinate. */
  totalRows: TotalRows
  /** Physical lines, when the backend knows them. The status bar's count. */
  totalLines: number | null
}

/**
 * Opens a viewer session for a file. Returns session metadata + initial lines.
 *
 * `volumeId` is the volume the file lives on (`'root'` for the local drive). A file
 * INSIDE a `.zip` on a remote parent (direct SMB / MTP) is previewed by pulling the
 * entry through that volume, so the id must be the pane's, not a hardcoded root.
 *
 * `windowLabel` links the session to the owning viewer window so the backend can
 * free the session when the window is closed via the titlebar X (a path that never
 * fires `viewerClose`). Pass `getCurrentWindow().label`. Defaults to `''` (no
 * mapping) for callers without an owning window.
 *
 * `rows` is how the session shows its rows: `'logDisplay'` for Cmdr's own log (markers
 * hidden, each marked value as itself), `'raw'` for everything else. `reason` is `'step'` for a
 * file the window stepped to (`viewerStep`), which the backend doesn't count as an open.
 */
export async function viewerOpen(
  path: string,
  volumeId = 'root',
  windowLabel = '',
  rows: RowText = 'raw',
  reason: OpenReason = 'asked',
): Promise<ViewerOpenResult> {
  const res = await commands.viewerOpen(path, volumeId, windowLabel, rows, reason)
  if (res.status === 'error') throwViewerError(res.error)
  return res.data
}

/**
 * Throws a viewer failure carrying the typed `ViewerError` on a `viewerError`
 * property, so the caller can branch on the VARIANT (the archive family:
 * `tooLargeToPreview`, `archive`; the deadline: `timedOut`) and render friendly
 * per-variant copy. The `Error.message` is a best-effort diagnostic for logs and
 * generic consumers; ❌ nothing a user reads comes from it.
 */
function throwViewerError(error: ViewerError): never {
  const message = 'message' in error ? error.message : error.kind
  throw Object.assign(new Error(message), { viewerError: error })
}

/** The typed viewer refusal behind a caught value, or `null` when it isn't one. */
export function asViewerError(error: unknown): ViewerError | null {
  if (typeof error !== 'object' || error === null) return null
  const carried = (error as { viewerError?: unknown }).viewerError
  return typeof carried === 'object' && carried !== null && 'kind' in carried ? (carried as ViewerError) : null
}

/**
 * Opens a fresh full text session for a file, bypassing media detection. Backs the
 * viewer's "View as text" override for an image / PDF: the caller swaps to the new
 * session and closes the old media one. Returns a `kind: 'text'` result with the
 * line fields populated, exactly like a text-detected `viewerOpen`.
 */
export async function viewerOpenAsText(
  path: string,
  volumeId = 'root',
  windowLabel = '',
  reason: OpenReason = 'asked',
): Promise<ViewerOpenResult> {
  const res = await commands.viewerOpenAsText(path, volumeId, windowLabel, reason)
  if (res.status === 'error') throwViewerError(res.error)
  return res.data
}

/**
 * Fetches lines from a viewer session.
 *
 * A refusal throws the backend's typed `ViewerError`; `asViewerError` gets it
 * back, so the deadline is a variant (`timedOut`) rather than a flag beside a
 * sentence.
 */
export const viewerGetLines = unwrapIpc(() => commands.viewerGetLines, throwViewerError)

/** Bounded raw bytes for the binary and hex viewer modes. */
export const viewerGetBytes = unwrapIpc(() => commands.viewerGetBytes, throwViewerError)

/**
 * A Markdown session's document as sanitized HTML. Its images carry `data-md-image`
 * markers (`local:<token>`, `remote:<token>`, `blocked`) instead of a `src`.
 */
export const viewerRenderMarkdown = unwrapIpc(() => commands.viewerRenderMarkdown, throwViewerError)

/** The user's "Load remote images" for one Markdown session. */
export const viewerAllowRemoteImages = unwrapVoidIpc(() => commands.viewerAllowRemoteImages, throwViewerError)

/**
 * Follows a link clicked in a Markdown session's rendered view. A web or mail link has
 * already opened in the user's browser or mail app when this returns; the rest says what
 * the viewer does: scroll to an anchor, open a file in this window, or nothing.
 */
export const viewerFollowMarkdownLink = unwrapIpc(() => commands.viewerFollowMarkdownLink, throwViewerError)

/** Starts a background search in the viewer session. */
export const viewerSearchStart = unwrapVoidIpc(() => commands.viewerSearchStart)

/** Polls search progress and new matches since `sinceIndex`. */
export const viewerSearchPoll = unwrapIpc(() => commands.viewerSearchPoll)

/** Cancels an ongoing search. */
export const viewerSearchCancel = unwrapVoidIpc(() => commands.viewerSearchCancel)

/**
 * Starts a search of the session's original bytes (the Hex and Binary views), canceling
 * its earlier search of either kind. A query that can't be searched for answers `refused`
 * with its typed problem. Stop it with `viewerSearchCancel`.
 */
export const viewerByteSearchStart = unwrapIpc(() => commands.viewerByteSearchStart, throwViewerError)

/** Polls a byte search: its status and the match offsets found since `sinceIndex`. */
export const viewerByteSearchPoll = unwrapIpc(() => commands.viewerByteSearchPoll, throwViewerError)

/** Gets the current status of a viewer session (backend type, indexing state). */
export const viewerGetStatus = unwrapIpc(() => commands.viewerGetStatus)

/** Closes a viewer session and frees resources. */
export const viewerClose = unwrapVoidIpc(() => commands.viewerClose)

/** Syncs the viewer menu "Word wrap" check state (called when toggled via keyboard). */
export const viewerSetWordWrap = unwrapVoidIpc(() => commands.viewerSetWordWrap)

/**
 * Pops the viewer's right-click menu (Copy, Select all) at the pointer, native or in-page by the
 * platform (`popContextMenu`). Copy is greyed unless `hasSelection`; the pick comes back through
 * `onViewerContextMenuAction`.
 */
export async function showViewerContextMenu(hasSelection: boolean): Promise<void> {
  await popContextMenu({ menu: 'viewer', hasSelection }, async () => {
    const res = await commands.showViewerContextMenu(hasSelection)
    if (res.status === 'error') throwIpcError(res.error)
  })
}

/**
 * Tells the viewer menu bar whether this viewer's search box holds keyboard focus, which is what
 * decides whether its Edit > Cut and Edit > Paste look live: that box is the only editable field
 * in the window. Push it on the input's focus and blur, when the search bar closes, and on the
 * window's focus-gain, so a switch between two viewers can't leave the shared bar stale.
 */
export const viewerSetSearchInputFocused = unwrapVoidIpc(() => commands.viewerSetSearchInputFocused)

/**
 * Tells the viewer menu bar whether this viewer can step back or forward through the
 * documents its links led to, which greys Go > Back and Go > Forward. Push it when the
 * history changes while this window has focus, and on the window's focus-gain.
 */
export const viewerSetHistoryState = unwrapVoidIpc(() => commands.viewerSetHistoryState)

/**
 * Says the viewer window `windowLabel` is about to open the file `name` of the pane listing
 * `listingId`, so it can step through that folder, or through the files named in `among` alone.
 * Call it before creating the window.
 */
export const viewerRegisterStepOrigin = forwardIpc(() => commands.viewerRegisterStepOrigin)

/** Which ways this window has a file to step to. Neither when it wasn't opened from a pane's folder. */
export const viewerCanStep = forwardIpc(() => commands.viewerCanStep)

/**
 * Moves this window to the next or previous file of its folder and answers the file to open
 * (`viewerOpen` with the reason `'step'`). The pane's cursor follows by itself.
 */
export const viewerStep = forwardIpc(() => commands.viewerStep)

/** Tells the native menu bar which ways this window can step: as `viewerSetHistoryState` does. */
export const viewerSetStepState = forwardIpc(() => commands.viewerSetStepState)

/**
 * Reads a logical `(line, offset)` range of the file as a single UTF-8 string.
 *
 * Returns a typed result so the caller can match on the `ViewerError` variant tag
 * (per the no-string-classification rule). Specifically, `kind: 'cancelled'` is the
 * expected outcome after `viewerCancelRead` lands, and `kind: 'timedOut'` reports an
 * IPC-level timeout (read continues if the per-read cancel flag isn't set).
 */
export async function viewerReadRange(
  sessionId: string,
  readId: number,
  anchor: RangeEnd,
  focus: RangeEnd,
): Promise<{ ok: true; text: string } | { ok: false; error: ViewerError }> {
  const res = await commands.viewerReadRange(sessionId, readId, anchor, focus)
  if (res.status === 'ok') return { ok: true, text: res.data }
  return { ok: false, error: res.error }
}

/**
 * Flips the cancel flag for an in-flight range read. Returns the typed result; an
 * unknown `readId` is treated as a no-op on the backend, so the caller can fire-and-
 * forget without checking.
 */
export async function viewerCancelRead(
  sessionId: string,
  readId: number,
): Promise<{ ok: true } | { ok: false; error: ViewerError }> {
  const res = await commands.viewerCancelRead(sessionId, readId)
  if (res.status === 'ok') return { ok: true }
  return { ok: false, error: res.error }
}

/**
 * Reads a range and writes it to `destPath` atomically. Used by the "Save as file..."
 * action in the copy-confirm and copy-refuse dialogs. Returns a typed result; the same
 * `Cancelled` / `TimedOut` / other variants surface as for `viewerReadRange`. On success,
 * `savedAs` says whether the file is UTF-8 text or the source's own encoding (when the
 * selection held characters the decode lost).
 */
export async function viewerWriteRangeToFile(
  sessionId: string,
  readId: number,
  anchor: RangeEnd,
  focus: RangeEnd,
  destPath: string,
): Promise<{ ok: true; savedAs: SavedAs } | { ok: false; error: ViewerError }> {
  const res = await commands.viewerWriteRangeToFile(sessionId, readId, anchor, focus, destPath)
  if (res.status === 'ok') return { ok: true, savedAs: res.data }
  return { ok: false, error: res.error }
}

// Passthroughs: callers branch on the typed `Result`/error discriminant directly.

/** Switches the active encoding for a session. */
export const viewerSetEncoding = forwardIpc(() => commands.viewerSetEncoding)

/** Toggles tail mode for a viewer session (auto-follow new bytes as the file grows). */
export const viewerSetTailMode = forwardIpc(() => commands.viewerSetTailMode)

/**
 * Hands Edit > Copy or Select all to the native responder chain, for the one view whose
 * selection only that chain reaches: the PDF embed.
 */
export const viewerForwardEditActionToPage = forwardIpc(() => commands.viewerForwardEditActionToPage)

/** Reopens the viewer's backend against the file on disk under the session's current encoding. */
export const viewerReload = forwardIpc(() => commands.viewerReload)

/** Fetches the encoding-picker options (all, detected, current) for a text session. */
export const viewerGetEncodingOptions = forwardIpc(() => commands.viewerGetEncodingOptions)
