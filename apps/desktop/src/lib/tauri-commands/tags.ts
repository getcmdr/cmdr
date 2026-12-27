// The deferred, visible-row enrichment commands: macOS Finder color tags
// (toggling a tag across paths, reading fresh tag data into a cached listing)
// and packages macOS reports for dotted folders the package list doesn't know.

import { type UnlistenFn } from '@tauri-apps/api/event'
import { commands, events } from '#lib/ipc/bindings.js'
import type { Initiator, TagRenameRequest, TagsSkipped, WriteOperationStartResult } from '#lib/ipc/bindings.js'
import { forwardIpc, throwIpcError } from './ipc-types'

/**
 * Listens for `tags-skipped`: a tag change left `count` files alone because their
 * existing tags couldn't be read or decoded, and `gone` more because they aren't there anymore. Emitted by both the keyboard command
 * and the context-menu circles.
 */
export function onTagsSkipped(handler: (skipped: TagsSkipped) => void): Promise<UnlistenFn> {
  return events.tagsSkipped.listen((event) => {
    handler(event.payload)
  })
}

/**
 * Listens for `tags-may-have-changed`: rows whose tags may read differently on disk now, for
 * a view whose rows no listing holds (`#lib/search/snapshot-tags.ts`).
 */
export function onTagsMayHaveChanged(handler: (paths: string[]) => void): Promise<UnlistenFn> {
  return events.tagsMayHaveChanged.listen((event) => {
    handler(event.payload.paths)
  })
}

/** Reads the tags of `paths` on a volume, for rows no listing holds. A path that couldn't be read is left out. */
export const readTags = forwardIpc(() => commands.readTags)

/**
 * Toggles a Finder color tag (`color` 1..=7) across `paths`, then patches the
 * resulting tags into the cached listing so the panes re-render immediately.
 * Off macOS this is a no-op.
 */
export const toggleTags = forwardIpc(() => commands.toggleTags)

/**
 * What the given rows carry, for the tag editor's tri-state rows: each tag once (case and
 * Unicode form folded), with how many items carry it. `timedOut` answers an empty summary.
 */
export const getTagsOnSelection = forwardIpc(() => commands.getTagsOnSelection)

/**
 * Applies the tag editor's staged adds and removes: one write per item, every other tag kept,
 * journaled as ONE operation (its id comes back for the toast's Undo). A bad name refuses typed
 * (`TagEditRefusal`) before anything is read.
 */
export const editTags = forwardIpc(() => commands.editTags)

/** Every name macOS gives the seven system color tags, per color 1-7, in every language it ships, and red's on this Mac today. */
export const getSystemTagColorNames = forwardIpc(() => commands.getSystemTagColorNames)

/** The names the tag editor suggests: tags Cmdr has seen or written, Finder's own list, and the seven colors. */
export const getTagSuggestions = forwardIpc(() => commands.getTagSuggestions)

/**
 * The rename dialog's count: how many items in the scope carry the tag, and how many already
 * carry the new name (a merge). Reads only. `null` when it was stopped or can't run here.
 */
export const countTagRename = forwardIpc(() => commands.countTagRename)

/** Stops a running rename count (the dialog closed, or the scope changed). */
export const cancelTagRenameCount = forwardIpc(() => commands.cancelTagRenameCount)

/**
 * Starts renaming a tag as a managed operation (progress, Stop, Undo). A refusal throws the typed
 * `WriteOperationError` like every start.
 */
export async function startTagRename(
  volumeId: string,
  request: TagRenameRequest,
  progressIntervalMs: number,
  initiator: Initiator,
): Promise<WriteOperationStartResult> {
  const res = await commands.startTagRename(volumeId, request, progressIntervalMs, initiator)
  if (res.status === 'error') throwIpcError(res.error)
  return res.data
}

/**
 * Reads macOS Finder tags for the given paths and patches them into the cached
 * listing, emitting a coalesced `directory-diff` so the panes show the colored
 * dots.
 */
export const enrichTags = forwardIpc(() => commands.enrichTags)

/**
 * Asks macOS which of the given visible paths are packages the backend's package
 * list doesn't know (`Logo.sketchbundle`), and patches them into the cached
 * listing (`isPackage`, a `pkg:` icon), emitting a `directory-diff` for the rows
 * that changed. The backend filters to dotted folder names itself, and does
 * nothing on a non-local volume or off macOS.
 */
export const enrichPackages = forwardIpc(() => commands.enrichPackages)
