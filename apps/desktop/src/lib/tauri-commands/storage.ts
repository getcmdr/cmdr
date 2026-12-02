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

/**
 * Lists all mounted volumes.
 * Available on macOS and Linux.
 * @returns Array of VolumeInfo objects, sorted with root first
 */
export async function listVolumes(): Promise<TimedOut<VolumeInfo[]>> {
  try {
    return (await commands.listVolumes()) as TimedOut<VolumeInfo[]>
  } catch {
    // Command not available (non-macOS) - return empty array
    return { data: [], timedOut: false }
  }
}

/** Triggers a `volumes-changed` broadcast; rejection means the IPC bridge itself broke. */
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

export const ejectVolume = unwrapIpc(() => commands.ejectVolume, throwEjectError)

export const ejectAllOnDisk = unwrapIpc(() => commands.ejectAllOnDisk, throwEjectError)

export const getBusyVolumeIds = forwardIpc(() => commands.getBusyVolumeIds)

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

export const onVolumeUnmounted = listenEvent(() => events.volumeUnmounted)

export const onVolumeRootChanged = listenEvent(() => events.volumeRootChanged)

export const onServerPlaceMoved = listenEvent(() => events.serverPlaceMoved)

export const onVolumeConnectionChanged = listenEvent(() => events.volumeConnectionChanged)

export const onVolumeReconnectRequested = listenEvent(() => events.volumeReconnectRequested)

export const onVolumesBusyChanged = listenEvent(() => events.volumesBusyChanged)

export const onVolumesEjectingChanged = listenEvent(() => events.volumesEjectingChanged)

export const onVolumeContextAction = listenEvent(() => events.volumeContextAction)

// ============================================================================
// Disk space polling
// ============================================================================

export const watchVolumeSpace = forwardIpc(() => commands.watchVolumeSpace)

export const unwatchVolumeSpace = forwardIpc(() => commands.unwatchVolumeSpace)

export const onVolumeSpaceChanged = listenEvent(() => events.volumeSpaceChanged)

export const onLowDiskSpace = listenEvent(() => events.lowDiskSpace)

export async function setDiskSpaceThreshold(mb: number): Promise<void> {
  await commands.setDiskSpaceThreshold(Math.round(mb))
}

export const setDiskSpaceSizeFormat = forwardIpc(() => commands.setDiskSpaceSizeFormat)

export async function setLowDiskSpaceConfig(enabled: boolean, thresholdPercent: number): Promise<void> {
  await commands.setLowDiskSpaceConfig(enabled, Math.round(thresholdPercent))
}

export async function setIndexPauseFreeSpacePercent(percent: number): Promise<void> {
  await commands.setIndexPauseFreeSpacePercent(Math.round(percent))
}

// ============================================================================
// Permission checking
// ============================================================================

/** Always registered on every platform; rejection means the IPC bridge broke. */
export const checkFullDiskAccess = forwardIpc(() => commands.checkFullDiskAccess)

/** Safe to poll: avoids TCC-registration storm on denial. */
export const checkFullDiskAccessQuiet = forwardIpc(() => commands.checkFullDiskAccessQuiet)

export const getRestrictedPaths = forwardIpc(() => commands.getRestrictedPaths)

export const getMacosMajorVersion = forwardIpc(() => commands.getOsMajorVersion)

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
