// Volume management, space, and permissions

import { type UnlistenFn } from '@tauri-apps/api/event'
import type { VolumeInfo } from '../file-explorer/types'
import type { TimedOut } from './ipc-types'
import { getAppLogger } from '#lib/logging/logger.js'
import { throwEjectError } from '#lib/file-explorer/navigation/eject-error.js'
import {
  commands,
  events,
  type Location,
  type ResolveLocationResult,
  type RestoredTabPath,
  type SpaceInfo,
  type VolumeContextAction,
} from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, throwIpcError, unwrapIpc, unwrapVoidIpc } from './ipc-types'
import { withTimeout } from '#lib/utils/timing.js'

export type { Location, ResolveLocationResult, VolumeContextAction }

const log = getAppLogger('storage')

/** Default volume ID for the root filesystem */
export const DEFAULT_VOLUME_ID = 'root'

/** The volume list plus the location picker's letters by row id (`src-tauri/src/favorites/letters.rs`). */
export interface VolumeListing {
  data: VolumeInfo[]
  timedOut: boolean
  shortcuts: Record<string, string>
}

/**
 * Lists all mounted volumes, plus the picker's letters.
 * Available on macOS and Linux.
 * @returns Array of VolumeInfo objects, sorted with root first
 */
export async function listVolumes(): Promise<VolumeListing> {
  try {
    const listed = await commands.listVolumes()
    return { data: listed.data as VolumeInfo[], timedOut: listed.timedOut, shortcuts: listed.shortcuts }
  } catch {
    // Command not available (non-macOS) - return empty array
    return { data: [], timedOut: false, shortcuts: {} }
  }
}

/**
 * Triggers a fresh `volumes-changed` broadcast from the backend.
 * The result arrives via the event, not as a return value.
 *
 * `refresh_volumes` can't refuse, so a rejection means the IPC bridge itself
 * broke. It reaches the caller, since no `volumes-changed` follows one and the
 * caller is what knows a retry is waiting on it.
 */
export const refreshVolumes = forwardIpc(() => commands.refreshVolumes)

/**
 * Gets the default volume ID (root filesystem).
 * @returns The default volume ID string
 */
export async function getDefaultVolumeId(): Promise<string> {
  try {
    return await commands.getDefaultVolumeId()
  } catch {
    // Fallback for non-macOS
    return DEFAULT_VOLUME_ID
  }
}

/** Result of resolving a path to its containing volume via `statfs()`. */
export interface PathVolumeResolution {
  volume: VolumeInfo | null
  timedOut: boolean
}

/**
 * Resolves a path to its containing volume without enumerating all volumes.
 * Uses `statfs()` for local paths (<1ms), protocol dispatch for MTP/SMB.
 * @param path - The path to resolve
 * @returns The volume resolution result
 */
export async function resolvePathVolume(path: string): Promise<PathVolumeResolution> {
  try {
    return (await commands.resolvePathVolume(path)) as PathVolumeResolution
  } catch {
    // Command not available, return no volume, not timed out
    return { volume: null, timedOut: false }
  }
}

/**
 * Where a restored tab recorded on `volumeId` at `path` opens: as stored, on the volume's live
 * root when that root moved (a drive back on another letter), or `notReady` when the startup
 * sweep hasn't registered the volume yet (the tab then keeps its stored id and path, unprobed).
 * The backend waits up to 5 s for the sweep (`location/last_roots.rs::restored_tab_path`); an
 * IPC failure or a stall past that is `notReady` too, the answer that changes nothing.
 */
export async function liveVolumePath({ volumeId, path }: { volumeId: string; path: string }): Promise<RestoredTabPath> {
  const notReady: RestoredTabPath = { kind: 'notReady' }
  try {
    return await withTimeout(commands.liveVolumePath(volumeId, path), LIVE_VOLUME_PATH_TIMEOUT_MS, notReady)
  } catch {
    return notReady
  }
}

/** Above the backend's own 6 s bound, so its honest answer wins; fires only on a stalled IPC. */
const LIVE_VOLUME_PATH_TIMEOUT_MS = 7000

/** Frontend timeout for `resolveLocation`, the outer layer of the two-layer
 * timeout defense (the backend already caps the statfs at 2s). Slightly above
 * the backend cap so its honest `timedOut` flag wins when the filesystem hangs;
 * this only fires if the IPC channel itself stalls. */
const RESOLVE_LOCATION_TIMEOUT_MS = 3000

/**
 * Resolves a path into a `Location` (volume id + the path), the canonical
 * path→volume resolver for navigation edges. Wraps `resolve_location`, which
 * runs the full protocol dispatch (`mtp://` / `smb://` / local `statfs`), so it
 * resolves Cmdr's virtual paths too. `location: null` means no volume contains
 * the path; `timedOut: true` means the filesystem (or IPC) didn't respond.
 * @param path - The path to resolve
 * @returns The resolution result
 */
export async function resolveLocation(path: string): Promise<ResolveLocationResult> {
  try {
    return await withTimeout(commands.resolveLocation(path), RESOLVE_LOCATION_TIMEOUT_MS, {
      location: null,
      timedOut: true,
    })
  } catch {
    // Command not available (non-macOS/Linux): no volume, not timed out.
    return { location: null, timedOut: false }
  }
}

/** Space information for a volume: `SpaceInfo` from the generated bindings. */
export type { SpaceInfo } from '#lib/ipc/bindings.js'

/**
 * Gets space information (total and available bytes) for a volume at the given path.
 * @param path - Any path on the volume to get space info for
 * @returns Space info or null if unavailable
 */
export async function getVolumeSpace(path: string): Promise<TimedOut<SpaceInfo | null>> {
  try {
    return await commands.getVolumeSpace(path)
  } catch {
    // Command not available (non-macOS) - return null
    return { data: null, timedOut: false }
  }
}

/**
 * Ejects a mounted volume. Dispatches by kind: MTP devices close their USB
 * session, SMB shares run `diskutil unmount` (FSEvents handles the smb2
 * teardown), and physical or disk-image volumes run `diskutil eject` (powers
 * down USB devices, detaches DMGs).
 *
 * Resolves once the unmount or disconnect is initiated. The volume disappears
 * from the picker shortly after, via `volume-unmounted` or
 * `mtp-device-disconnected`. A call for a volume whose eject is still running
 * joins that eject and settles with its answer. A refusal throws an
 * `EjectFailure` carrying the typed `EjectError`; `asEjectError` gets it back,
 * and `renderEjectError` words it.
 *
 * `shownRoot` is the row's own `path`, as the control pressed shows it: a Windows share on two drive letters
 * gives up that one.
 */
export const ejectVolume = unwrapIpc(() => commands.ejectVolume, throwEjectError)

/** Ejects every volume on `volumeId`'s physical disk, and the disk: the volume menu's "Eject all". */
export const ejectAllOnDisk = unwrapIpc(() => commands.ejectAllOnDisk, throwEjectError)

/**
 * Returns the IDs of volumes that currently have a copy / move / delete
 * operation reading from or writing to them. The volume picker bootstraps its
 * busy set from this, then keeps it live via the `volumes-busy-changed` event,
 * to disable Eject for a device while a transfer touches it.
 */
export const getBusyVolumeIds = forwardIpc(() => commands.getBusyVolumeIds)

/**
 * Returns the IDs of volumes whose eject is still running. The volume picker
 * bootstraps its ejecting set from this, then keeps it live via the
 * `volumes-ejecting-changed` event, to show those Eject controls in progress.
 */
export const getEjectingVolumeIds = forwardIpc(() => commands.getEjectingVolumeIds)

/** Volume-list-changed payload, with `data` exposed as the FE-wide `VolumeInfo` type. */
export interface VolumesChangedPayload {
  data: VolumeInfo[]
  timedOut: boolean
  /**
   * A local discovery is still running: the local part is the cached snapshot and
   * another event follows. Like `timedOut`, don't retire anything by its absence.
   */
  discoveryPending: boolean
  /** The location picker's letters by row id: `fav-<id>` for a favorite, the volume id otherwise. */
  shortcuts: Record<string, string>
}

/**
 * Subscribes to backend-pushed volume-list updates. The wire payload is the typed
 * `tauri-specta` `VolumesChanged` event; `data` is re-typed to the FE-wide
 * `VolumeInfo` (same cast `listVolumes` applies, bridging the `LocationInfo`
 * null-vs-undefined optional shape). Call the returned `UnlistenFn` on destroy.
 */
export function onVolumesChanged(handler: (payload: VolumesChangedPayload) => void): Promise<UnlistenFn> {
  return events.volumesChanged.listen((event) => {
    handler(event.payload as VolumesChangedPayload)
  })
}

/**
 * Subscribes to per-volume unmount events. The handler receives the gone volume's
 * path so panes can redirect off it.
 * Call the returned `UnlistenFn` on component destroy to avoid leaks.
 */
export const onVolumeUnmounted = listenEvent(() => events.volumeUnmounted)

/**
 * Subscribes to `volume-root-changed`: saving an edit to a connected place moved
 * its root, its start folder, or both, and the registry already serves the new
 * root. Every path in the payload is an app path. Call the returned `UnlistenFn`
 * on destroy.
 */
export const onVolumeRootChanged = listenEvent(() => events.volumeRootChanged)

/**
 * Subscribes to a saved server moving to a new address: its places have new
 * volume ids, and every app path on them a new prefix. Call the returned
 * `UnlistenFn` on destroy.
 */
export const onServerPlaceMoved = listenEvent(() => events.serverPlaceMoved)

/**
 * Subscribes to a saved SMB server being forgotten: its places and share lists leave the
 * panes' remembered paths. Call the returned `UnlistenFn` on destroy.
 */
export const onServerForgotten = listenEvent(() => events.serverForgotten)

/**
 * Subscribes to session-health changes on a connecting volume: it went `connected`,
 * `disconnected`, or `needs_credentials` (a reconnect gave up on a stale password).
 *
 * Backend-neutral: direct-SMB volumes emit it today, and the next connecting backend
 * (FTP, S3, SFTP) reuses the same channel. Call the returned `UnlistenFn` on destroy.
 */
export const onVolumeConnectionChanged = listenEvent(() => events.volumeConnectionChanged)

/**
 * Subscribes to the backend asking the reconnect manager to take a registered volume whose
 * session dropped (Ask Cmdr's `connect_volume`). The same move a pane landing on that volume
 * makes, so recovery keeps its one owner. Call the returned `UnlistenFn` on destroy.
 */
export const onVolumeReconnectRequested = listenEvent(() => events.volumeReconnectRequested)

/**
 * Subscribes to busy-volume-set changes. The handler receives the sorted list of
 * volume IDs with an in-flight copy / move / delete operation.
 * Call the returned `UnlistenFn` on component destroy to avoid leaks.
 */
export const onVolumesBusyChanged = listenEvent(() => events.volumesBusyChanged)

/**
 * Subscribes to ejecting-volume-set changes. The handler receives the sorted list
 * of volume IDs whose eject is still running.
 * Call the returned `UnlistenFn` on component destroy to avoid leaks.
 */
export const onVolumesEjectingChanged = listenEvent(() => events.volumesEjectingChanged)

/**
 * Subscribes to volume-context-menu actions (currently just "eject") emitted by the
 * native breadcrumb context menu. The handler receives `{ action, volumeId, volumeName }`.
 * Returns an `UnlistenFn` — call it on component destroy to avoid leaks.
 */
export const onVolumeContextAction = listenEvent(() => events.volumeContextAction)

// ============================================================================
// Disk space polling
// ============================================================================

/**
 * Registers a watcher for live disk-space monitoring.
 * The backend will poll this volume and emit `volume-space-changed` events
 * when available space changes beyond the configured threshold.
 *
 * @param watcherId - Unique ID for this watcher (typically the pane ID).
 *   Multiple watchers can watch the same volume independently.
 */
export const watchVolumeSpace = forwardIpc(() => commands.watchVolumeSpace)

/**
 * Stops live disk-space monitoring for this watcher. Other watchers on the
 * same volume are unaffected.
 */
export const unwatchVolumeSpace = forwardIpc(() => commands.unwatchVolumeSpace)

/**
 * Subscribes to live disk-space updates from the backend poller. The payload is
 * the typed `tauri-specta` event, so `volumeId` and the `space` union
 * are checked at compile time against the Rust `VolumeSpaceChanged` struct.
 * Call the returned `UnlistenFn` in `onDestroy` to avoid leaks.
 */
export const onVolumeSpaceChanged = listenEvent(() => events.volumeSpaceChanged)

/**
 * Subscribes to the backend low-disk-space warning. The payload is the typed
 * `tauri-specta` event, so `volumeId` / `freePercent` / `thresholdPercent` (and
 * the byte fields) are checked at compile time against the Rust `LowDiskSpacePayload`.
 * Call the returned `UnlistenFn` on component destroy to avoid leaks.
 */
export const onLowDiskSpace = listenEvent(() => events.lowDiskSpace)

/**
 * Updates the disk space change threshold at runtime (in MB).
 */
export async function setDiskSpaceThreshold(mb: number): Promise<void> {
  await commands.setDiskSpaceThreshold(Math.round(mb))
}

/**
 * Tells the disk-space poller which base the readout rounds in (`appearance.fileSizeFormat`), so it
 * emits only when the displayed figures would change.
 */
export const setDiskSpaceSizeFormat = forwardIpc(() => commands.setDiskSpaceSizeFormat)

/**
 * Updates the low-disk-space warning config at runtime. `enabled` registers or
 * removes the backend's boot-volume watcher; `thresholdPercent` is the
 * free-space percent that trips the warning.
 */
export async function setLowDiskSpaceConfig(enabled: boolean, thresholdPercent: number): Promise<void> {
  await commands.setLowDiskSpaceConfig(enabled, Math.round(thresholdPercent))
}

/**
 * Updates the free-space percent of the startup disk below which the drive index
 * pauses (`advanced.indexPauseFreeSpacePercent`), separate from the warning's threshold.
 */
export async function setIndexPauseFreeSpacePercent(percent: number): Promise<void> {
  await commands.setIndexPauseFreeSpacePercent(Math.round(percent))
}

// ============================================================================
// Permission checking
// ============================================================================

/**
 * Checks if the app has full disk access.
 * On macOS, checks the actual FDA status. On Linux, always returns true (no sandboxing).
 *
 * Rejects when the OS doesn't answer within two seconds (its permission service can hang) or the IPC
 * bridge broke. That reaches the caller rather than reading as "granted".
 * @returns True if the app has FDA, false otherwise
 */
export const checkFullDiskAccess = unwrapIpc(() => commands.checkFullDiskAccess)

/**
 * Polls full disk access status without TCC-registration side effects.
 *
 * Unlike `checkFullDiskAccess`, this doesn't fire the `mmap` / `NSData` /
 * `read_dir` registration storm on a denial, so it's safe to call repeatedly.
 * The onboarding FDA step polls it every 500 ms to detect a same-session grant.
 * Use `checkFullDiskAccess` for the one-shot registration moments (it's the
 * call that gets Cmdr into the Full Disk Access list). A rejection reaches the
 * caller, like `checkFullDiskAccess`'s.
 * @returns True if the app has FDA, false otherwise
 */
export const checkFullDiskAccessQuiet = unwrapIpc(() => commands.checkFullDiskAccessQuiet)

/**
 * Returns the current set of TCC-restricted paths (sorted, absolute). Used by
 * `#lib/stores/restricted-paths-store.svelte.ts` to hydrate the in-memory set
 * before the first `restricted-paths-changed` event arrives.
 */
export const getRestrictedPaths = forwardIpc(() => commands.getRestrictedPaths)

/**
 * Returns the macOS major version (e.g. 14 for Sonoma), or 0 on Linux, which registers the command too.
 * A rejection means the IPC bridge broke, and reaches the caller rather than reading as 0.
 */
export const getMacosMajorVersion = forwardIpc(() => commands.getOsMajorVersion)

/**
 * Opens System Settings on the Full Disk Access pane (macOS). Linux has no such pane and refuses.
 *
 * Rejects when System Settings didn't open (the backend waits on `open`'s exit status), so the
 * caller can show the way there instead: a surface that swallows it tells the person Settings is
 * open when it isn't.
 */
export const openPrivacySettings = unwrapVoidIpc(() => commands.openPrivacySettings)

/**
 * Opens an `x-apple.systempreferences:` deep link via `open(1)` on macOS.
 *
 * Used by friendly-error markdown links (e.g. iCloud TCC hint) that point at
 * specific System Settings panes. We don't go through `openExternalUrl` because
 * the Tauri opener plugin's default URL allowlist (http/https/mailto/tel) rejects
 * the `x-apple.systempreferences:` scheme silently. The Rust-side command also
 * validates the scheme, so passing arbitrary URLs through here is safe.
 *
 * Fire-and-forget for its link-click callers: a refusal is logged, never thrown.
 */
export async function openSystemSettingsUrl(url: string): Promise<void> {
  try {
    const res = await commands.openSystemSettingsUrl(url)
    if (res.status === 'error') throwIpcError(res.error)
  } catch (error) {
    log.warn("Couldn't open the System Settings link {url}: {error}", { url, error })
  }
}

/**
 * Opens System Settings at Privacy & Security > Local Network, where Cmdr's
 * permission to reach LAN servers is switched. Fire-and-forget, like
 * `openSystemSettingsUrl`.
 */
export async function openLocalNetworkSettings(): Promise<void> {
  await openSystemSettingsUrl('x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork')
}

/**
 * Opens System Settings at Privacy & Security > Automation, where Cmdr's permission
 * to control Finder (which Get info needs) is switched. Fire-and-forget, like
 * `openSystemSettingsUrl`.
 */
export async function openAutomationSettings(): Promise<void> {
  await openSystemSettingsUrl('x-apple.systempreferences:com.apple.preference.security?Privacy_Automation')
}

/** Opens the system appearance settings. On macOS, opens System Settings > Appearance. On Linux, opens the DE-specific appearance settings. */
export async function openAppearanceSettings(): Promise<void> {
  try {
    const res = await commands.openAppearanceSettings()
    if (res.status === 'error') throwIpcError(res.error)
  } catch (error) {
    log.warn('Failed to open appearance settings: {error}', { error })
  }
}
