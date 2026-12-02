// Multi-Rename Tool (⌃M): the session, its preview pages, the read of its files' EXIF and tags, apply, Results,
// presets, the last settings, and the fields' history. The work and the filenames are the backend's (`src-tauri/src/multi_rename/`); these are
// pass-throughs.

import {
  commands,
  events,
  type FieldGap,
  type FieldHistoryEntry,
  type FieldSample,
  type FieldSamples,
  type FieldUsage,
  type HistoryField,
  type MediaField,
  type MediaFieldOverview,
  type MediaOverview,
  type MediaProgress,
  type MultiRenameError,
  type MultiRenameMediaProgress,
  type MultiRenameLastSettings,
  type MultiRenameOpened,
  type MultiRenamePreset,
  type MultiRenamePreview,
  type MultiRenameSpec,
  type MultiRenameStarted,
  type PreviewCounts,
  type PresetMove,
  type PresetSaveRefusal,
  type PresetSeed,
  type PreviewFilter,
  type PreviewRow,
  type RangeSample,
  type RenameExample,
  type RowMove,
} from '#lib/ipc/bindings.js'
import { PresetSaveFailure } from '#lib/multi-rename/preset-save-refusal.js'
import { forwardIpc, listenEvent, unwrapIpc } from './ipc-types'

export type {
  FieldGap,
  FieldHistoryEntry,
  FieldSample,
  FieldSamples,
  FieldUsage,
  HistoryField,
  MediaField,
  MediaFieldOverview,
  MediaOverview,
  MediaProgress,
  MultiRenameError,
  MultiRenameMediaProgress,
  MultiRenameLastSettings,
  MultiRenameOpened,
  MultiRenamePreset,
  MultiRenamePreview,
  MultiRenameSpec,
  MultiRenameStarted,
  PreviewCounts,
  PresetMove,
  PresetSeed,
  PreviewFilter,
  PreviewRow,
  RangeSample,
  RenameExample,
  RowMove,
}

/** A typed answer the sheet words itself: the value, or why there is none. */
export type MultiRenameResult<T> = { ok: true; value: T } | { ok: false; error: MultiRenameError }

function result<T>(
  res: { status: 'ok'; data: T } | { status: 'error'; error: MultiRenameError },
): MultiRenameResult<T> {
  return res.status === 'ok' ? { ok: true, value: res.data } : { ok: false, error: res.error }
}

/**
 * Opens a session over a pane's selection: `selectedIndices` are backend row
 * numbers in rename order (`null` for every row the pane shows), read at the
 * pane's applied `expectedSequence`. `selectionChanged` when they're stale.
 */
export async function openMultiRename(
  listingId: string,
  includeHidden: boolean,
  selectedIndices: number[] | null,
  expectedSequence: number,
): Promise<MultiRenameResult<MultiRenameOpened>> {
  return result(await commands.openMultiRename(listingId, includeHidden, selectedIndices, expectedSequence))
}

/** The session's preview of `spec`: its id, the counts, and the first rows. */
export async function previewMultiRename(
  sessionId: string,
  spec: MultiRenameSpec,
): Promise<MultiRenameResult<MultiRenamePreview>> {
  return result(await commands.previewMultiRename(sessionId, spec))
}

/**
 * Rows `offset..offset + limit` of a preview, counted among all its rows or its problem
 * rows alone (`filter`). `previewOutOfDate` once a newer one replaced it.
 */
export async function getMultiRenamePreviewRows(
  sessionId: string,
  previewId: number,
  offset: number,
  limit: number,
  filter: PreviewFilter,
): Promise<MultiRenameResult<PreviewRow[]>> {
  return result(await commands.getMultiRenamePreviewRows(sessionId, previewId, offset, limit, filter))
}

/**
 * ⇧↑ / ⇧↓: moves the session's file at `row` one place in the rename order and answers
 * its new place (the same at that end). The preview on screen retires; preview again.
 */
export async function moveMultiRenameRow(
  sessionId: string,
  row: number,
  direction: RowMove,
): Promise<MultiRenameResult<number>> {
  return result(await commands.moveMultiRenameRow(sessionId, row, direction))
}

/**
 * What the range placeholder `token` (its text between the brackets, `N2-5`) takes from each
 * session file at `rows` (their places), as the latest preview lists them: the field's text and
 * the characters taken. The engine slices; the sheet only draws. `previewOutOfDate` while a move
 * has retired the preview.
 */
export async function getMultiRenameRangeSamples(
  sessionId: string,
  token: string,
  rows: number[],
): Promise<MultiRenameResult<RangeSample[]>> {
  return result(await commands.getMultiRenameRangeSamples(sessionId, token, rows))
}

/** How far the session's read of its files' EXIF and tags got. */
export async function getMultiRenameMediaProgress(sessionId: string): Promise<MultiRenameResult<MediaProgress>> {
  return result(await commands.getMultiRenameMediaProgress(sessionId))
}

/** The field picker's overview: how far the read got, and each field's example value from the session's files. */
export async function getMultiRenameMediaOverview(sessionId: string): Promise<MultiRenameResult<MediaOverview>> {
  return result(await commands.getMultiRenameMediaOverview(sessionId))
}

/**
 * The media placeholder `token` (its text between the brackets, `=exif.taken:d`) rendered alone on
 * the session files at `rows`, and how many files have it, fall back, miss it, or are still reading.
 */
export async function getMultiRenameFieldSamples(
  sessionId: string,
  token: string,
  rows: number[],
): Promise<MultiRenameResult<FieldSamples>> {
  return result(await commands.getMultiRenameFieldSamples(sessionId, token, rows))
}

export const prioritizeMultiRenameMedia = forwardIpc(() => commands.prioritizeMultiRenameMedia)

export const onMultiRenameMediaProgress = listenEvent(() => events.multiRenameMediaProgress)

export const renderMultiRenameExamples = forwardIpc(() => commands.renderMultiRenameExamples)

/**
 * Renames the rows preview `previewId` showed as ready, as one operation (queue,
 * Undo). `previewOutOfDate` when the folder changed since that preview.
 */
export async function applyMultiRename(
  sessionId: string,
  previewId: number,
): Promise<MultiRenameResult<MultiRenameStarted>> {
  return result(await commands.applyMultiRename(sessionId, previewId))
}

/** Results (⌥⏎): writes preview `previewId`'s rows as `old<TAB>new` lines and returns the file's path, for the editor. */
export async function writeMultiRenameNames(sessionId: string, previewId: number): Promise<MultiRenameResult<string>> {
  return result(await commands.writeMultiRenameNames(sessionId, previewId))
}

/** Reads the session's Results file back; answers how many rows now carry a typed name. */
export async function readMultiRenameNames(sessionId: string): Promise<MultiRenameResult<number>> {
  return result(await commands.readMultiRenameNames(sessionId))
}

/** Drops the names typed in Results, and its file: every row follows the settings again. */
export async function clearMultiRenameNames(sessionId: string): Promise<MultiRenameResult<null>> {
  return result(await commands.clearMultiRenameNames(sessionId))
}

export const closeMultiRename = forwardIpc(() => commands.closeMultiRename)

export const getMultiRenamePresets = forwardIpc(() => commands.getMultiRenamePresets)

function throwPresetSaveError(error: PresetSaveRefusal): never {
  throw new PresetSaveFailure(error)
}

/** Throws {@link PresetSaveFailure} (`listFull`) past the cap. */
export const saveMultiRenamePreset = unwrapIpc(() => commands.saveMultiRenamePreset, throwPresetSaveError)

export const deleteMultiRenamePreset = forwardIpc(() => commands.deleteMultiRenamePreset)

export const renameMultiRenamePreset = forwardIpc(() => commands.renameMultiRenamePreset)

export const moveMultiRenamePreset = forwardIpc(() => commands.moveMultiRenamePreset)

export const updateMultiRenamePreset = forwardIpc(() => commands.updateMultiRenamePreset)

export const getMultiRenameLastSettings = forwardIpc(() => commands.getMultiRenameLastSettings)

export const saveMultiRenameLastSettings = forwardIpc(() => commands.saveMultiRenameLastSettings)

export const getMultiRenameHistory = forwardIpc(() => commands.getMultiRenameHistory)
