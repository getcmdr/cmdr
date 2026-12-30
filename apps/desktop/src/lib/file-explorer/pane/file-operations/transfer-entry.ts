/**
 * The shared transfer entry seam: one guard chain and one source-volume
 * resolver that every transfer entry path (F5/F6, drag-and-drop, clipboard
 * paste) runs through, so the three paths prepare a transfer identically.
 *
 * Why this module exists: historically only F5/F6 ran the destination guards
 * (read-only alert, search-results refusal) and only F5/F6 carried a real
 * source volume id. Drag-and-drop hardcoded `sourceVolumeId = destVolumeId` (a
 * placeholder), so dropping MTP↔local stat'd the wrong volume and the dialog
 * showed 0 bytes / 0 files; and neither drop nor paste warned before a doomed
 * write into a read-only destination. Funneling all three through these two
 * functions removes both classes of bug at the source.
 *
 * Both functions are pure (the resolver takes `resolvePathVolume` as a dep), so
 * they're unit-testable without a running app.
 */
import { DEFAULT_VOLUME_ID } from '#lib/tauri-commands/index.js'
import { searchResultsNotAFolderToast } from '#lib/search/capabilities.js'
import { findVolumeIdForPath } from '../../drag/drop-operation'
import { getCommonParentPath, getDestinationVolumeInfo } from './transfer-operations'
import { capabilitiesForPane, type VolumeKind } from '../volume/volume-capabilities'
import { tString } from '#lib/intl/messages.svelte.js'
import { getAppLogger } from '#lib/logging/logger.js'
import { addToast } from '#lib/ui/toast/index.js'
import { readOnlyArchiveAlert } from './read-only-archive-alert'
import type { PathVolumeResolution } from '#lib/tauri-commands/index.js'
import type { VolumeInfo } from '../../types'

const log = getAppLogger('fileExplorer')

/** A blocking alert (read-only destination). */
export interface TransferGuardAlert {
  title: string
  message: string
}

/** A blocking toast (search-results destination — not a real folder). */
export interface TransferGuardToast {
  message: string
  level: 'warn'
}

/**
 * Outcome of the destination guard. `ok: true` means the transfer may proceed.
 * Otherwise exactly one of `alert` / `toast` carries the user-facing refusal the
 * caller surfaces through its own dialog/toast plumbing. The copy is the
 * E2E-asserted contract — never reword it here without updating the specs.
 */
export type TransferGuardResult =
  | { ok: true }
  | { ok: false; alert: TransferGuardAlert; toast?: undefined }
  | { ok: false; toast: TransferGuardToast; alert?: undefined }

/**
 * Runs the destination guards shared by every transfer entry path. Order
 * matches the original F5/F6 opener:
 *
 * 1. Search-results destination → not a folder, refuse with a toast. Gated on
 *    `!canWrite` SCOPED to the `search-results` kind so the wording stays
 *    correct (a network destination shares the `false` capability but isn't a
 *    misrendered "not a folder").
 * 2. Read-only ROUTED destination → refuse with an alert, worded per kind: a tar
 *    or 7z is browse + extract only, and a virtual `.git` snapshot has no
 *    directory behind it at all.
 * 3. Read-only destination → refuse with an alert. Read off the destination's
 *    `VolumeInfo.mountIsReadOnly` (a per-volume runtime flag, not a kind capability).
 *
 * A zip destination is NOT refused: it's the writable `archive` kind
 * (`canWrite: true`), so it passes steps 1 and 2 and the transfer routes into the
 * archive-edit flow (a zip on a read-only VolumeInfo is still caught by step 3).
 *
 * Returns `ok` when none fire. An unknown destination volume id (no `VolumeInfo`)
 * is allowed through: we can't prove it's read-only, the backend still rejects a
 * genuinely read-only write, and blocking on "unknown" would break legitimate
 * transfers to a freshly-mounted volume.
 *
 * `destPath` is the destination pane's current path (kind-from-path resolution,
 * e.g. distinguishing a `…/foo.zip/…` archive destination). It's optional so
 * existing callers keep working; omitting it defers to the id-based kind.
 */
export function checkTransferDestinationGuard(
  destVolumeId: string,
  volumes: VolumeInfo[],
  destPath?: string,
): TransferGuardResult {
  const destCaps = capabilitiesForPane(destVolumeId, destPath)
  if (!destCaps.canWrite && destCaps.kind === 'search-results') {
    return { ok: false, toast: { message: searchResultsNotAFolderToast(), level: 'warn' } }
  }
  // A server's share list holds shares, not a folder. ❗ The `network` kind too: a drop on a
  // share's ROW targets `smb://<server>/<share>`, which routes there, and so does the Servers list.
  if (destCaps.kind === 'share-list' || destCaps.kind === 'network') {
    return {
      ok: false,
      alert: {
        title: tString('fileExplorer.readOnly.shareListTitle'),
        message: tString('fileExplorer.readOnly.shareListDestinationMessage'),
      },
    }
  }

  const alert = readOnlyPlaceAlert(destVolumeId, volumes, destPath)
  return alert === null ? { ok: true } : { ok: false, alert }
}

/**
 * Why nothing can go into this place, nor be taken away from it, or `null` where both can. A move out of
 * one would have to delete the original there, so it asks this about its SOURCE too.
 */
function readOnlyPlaceAlert(
  volumeId: string,
  volumes: VolumeInfo[],
  path: string | undefined,
): TransferGuardAlert | null {
  const caps = capabilitiesForPane(volumeId, path)
  // A read-only archive (tar / 7z / a disk image) is browse + extract only. Refuse up front rather than
  // routing to the archive-edit flow that the backend would reject. A writable zip has `canWrite: true`
  // and falls through. `path` is set here: only a path can make a pane the `archive` kind.
  if (!caps.canWrite && caps.kind === 'archive' && path !== undefined) return readOnlyArchiveAlert(path)
  // A virtual `.git` snapshot has no directory behind it. Refuse up front rather than starting a transfer
  // the portal volume turns away with its typed read-only rejection.
  if (caps.kind === 'git-portal') {
    return {
      title: tString('fileExplorer.readOnly.gitPortalTitle'),
      message: tString('fileExplorer.readOnly.gitPortalMessage'),
    }
  }
  // Same for a restic repo's snapshot view: a backup takes no writes.
  if (caps.kind === 'restic') {
    return {
      title: tString('fileExplorer.readOnly.resticTitle'),
      message: tString('fileExplorer.readOnly.resticMessage'),
    }
  }
  const volume = getDestinationVolumeInfo(volumeId, volumes)
  if (volume?.mountIsReadOnly) {
    return {
      title: tString('fileExplorer.readOnly.deviceTitle'),
      message: tString('fileExplorer.readOnly.deviceMessage', { name: volume.name }),
    }
  }
  return null
}

/**
 * The ONE source guard every way of taking rows OUT of a pane runs: the F5/F6 opener
 * (keys, menu, MCP copy/move), ⌘C/⌘X, and a drag's start. A pane whose kind can't be a
 * source (`canBeSource: false`, from `capabilitiesForPane`) refuses before any dialog
 * opens or anything reaches the clipboard. Worded per kind: the Servers list has servers
 * and a server's share list has shares, neither files, and anything else that can't
 * export gets plain words.
 *
 * ❗ `canBeSource` greyed only the F-key bar until this existed: nothing else asked it.
 */
export function checkTransferSourceGuard(
  sourceVolumeId: string,
  sourcePath: string | undefined,
): { ok: true } | { ok: false; alert: TransferGuardAlert } {
  const caps = capabilitiesForPane(sourceVolumeId, sourcePath)
  if (caps.canBeSource) return { ok: true }
  return { ok: false, alert: notASourceAlert(caps.kind) }
}

/**
 * {@link checkTransferSourceGuard} for a MOVE, whose originals go: a read-only place (inside a disk image,
 * a tar, a git snapshot, a write-protected stick) refuses before the dialog, ❌ not after Enter.
 */
export function checkMoveSourceGuard(
  sourceVolumeId: string,
  volumes: VolumeInfo[],
  sourcePath: string | undefined,
): { ok: true } | { ok: false; alert: TransferGuardAlert } {
  const source = checkTransferSourceGuard(sourceVolumeId, sourcePath)
  if (!source.ok) return source
  const alert = readOnlyPlaceAlert(sourceVolumeId, volumes, sourcePath)
  return alert === null ? source : { ok: false, alert }
}

/** Why a pane of `kind` gives nothing to copy, in its own words. */
function notASourceAlert(kind: VolumeKind): TransferGuardAlert {
  // A pane stands on the `network` volume's root or on a share list, so `network` is the Servers list here.
  if (kind === 'network') {
    return {
      title: tString('fileExplorer.readOnly.serversListTitle'),
      message: tString('fileExplorer.readOnly.serversListSourceMessage'),
    }
  }
  if (kind === 'share-list') {
    return {
      title: tString('fileExplorer.readOnly.shareListTitle'),
      message: tString('fileExplorer.readOnly.shareListSourceMessage'),
    }
  }
  return {
    title: tString('fileExplorer.readOnly.notASourceTitle'),
    message: tString('fileExplorer.readOnly.notASourceMessage'),
  }
}

/**
 * Resolves the real source volume id for a set of source paths, so a DROPPED or
 * PASTED transfer carries the same accurate `sourceVolumeId` an F5/F6 transfer
 * does. NEVER returns a knowingly-wrong id: when resolution is genuinely
 * ambiguous (sources span volumes) or fails, it returns `DEFAULT_VOLUME_ID`
 * (root) — the honest "unknown", which gives a degraded-but-correct result
 * rather than stat'ing the wrong volume.
 *
 * Favorites (`category === 'favorite'`) are EXCLUDED from the candidate set:
 * they're pseudo-volumes that exist only in the volume picker, the backend
 * VolumeManager has no record of them, so resolving a path under a favorite's
 * root to its `fav-*` id makes dispatch fail with "Source volume 'fav-…' not
 * found". A favorite is a location on its BACKING volume (the local fs), so a
 * path under `~/Desktop` must resolve to `root`, not `fav-desktop`. Filtering
 * them out lets longest-prefix fall through to the real local root.
 *
 * Resolution order:
 * 1. Frontend longest-prefix match (`findVolumeIdForPath`) per path against the
 *    BACKEND-REAL volume roots (favorites filtered out) — handles local AND
 *    MTP-shaped paths (MTP volumes
 *    register an `mtp://…` root). If every path matches the SAME volume, use it
 *    (no backend round-trip).
 * 2. If the per-path matches DISAGREE, the sources span volumes — return root.
 * 3. If NO path matched a registered root (all `null`), ask the backend to
 *    resolve the common parent via `resolve_path_volume` (statfs / protocol
 *    dispatch). Use its volume id, else root.
 */
export async function resolveSourceVolumeId(
  paths: string[],
  volumes: readonly VolumeInfo[],
  resolvePathVolume: (path: string) => Promise<PathVolumeResolution>,
): Promise<string> {
  if (paths.length === 0) return DEFAULT_VOLUME_ID

  // Favorites are picker-only pseudo-volumes the backend can't dispatch against;
  // a path under one belongs to its backing real volume, so they never qualify
  // as a resolution candidate.
  const realVolumes = volumes.filter((v) => v.category !== 'favorite')

  const perPath = paths.map((p) => findVolumeIdForPath(p, realVolumes))
  const matched = perPath.filter((id): id is string => id !== null)

  if (matched.length === perPath.length) {
    // Every path resolved on the frontend. Same volume → use it; otherwise the
    // sources span volumes → honest unknown.
    const first = matched[0]
    return matched.every((id) => id === first) ? first : DEFAULT_VOLUME_ID
  }

  if (matched.length > 0) {
    // Some paths matched a registered root and some didn't — a mixed batch we
    // can't honestly pin to one volume.
    return DEFAULT_VOLUME_ID
  }

  // No registered root matched. Ask the backend about the common parent.
  const resolution = await resolvePathVolume(getCommonParentPath(paths))
  return resolution.volume?.id ?? DEFAULT_VOLUME_ID
}

/**
 * `resolveSourceVolumeId` for a paste or a drop. `null` when asking the backend broke down:
 * a toast has said so, and the caller starts nothing, ❌ never on a guessed volume.
 */
export async function sourceVolumeIdOrToast(
  paths: string[],
  volumes: readonly VolumeInfo[],
  resolvePathVolume: (path: string) => Promise<PathVolumeResolution>,
): Promise<string | null> {
  try {
    return await resolveSourceVolumeId(paths, volumes, resolvePathVolume)
  } catch (error) {
    log.warn('Asking which volume holds the sources broke down, so no transfer starts: {error}', { error })
    addToast(tString('fileExplorer.clipboard.sourceDriveUnknown'), { level: 'warn', id: 'source-drive-unknown' })
    return null
  }
}
