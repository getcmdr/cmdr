import { shownFolderName } from '#lib/file-operations/transfer/transfer-dialog-utils.js'
import { getDeviceDisplayPath, isDeviceScheme } from '#lib/adb/adb-path-utils.js'
import { NETWORK_VOLUME_PATH } from '../pane/navigate/navigate-refusals'
import { tString } from '#lib/intl/messages.svelte.js'
import { getMutationTick, getSnapshot, snapshotIdFromPanePath } from '#lib/search/snapshot-store.svelte.js'
import type { Location } from '#lib/tauri-commands/index.js'
import { capabilitiesForPane } from '../pane/volume/volume-capabilities'
import { shareListServerLabel } from '../network/share-list-label'

/**
 * Derives the user-facing label for a tab from its path.
 *
 * Normally the basename is the right thing to show ("Documents" for
 * `/Users/test_user_14/Documents`, "/" for the local filesystem root). But an MTP path
 * (`mtp://{deviceId}/{storageId}/inner/path`) puts the raw storage id as the
 * last segment at the storage root, which surfaced as the tab title "65537"
 * (0x10001 = Internal Storage). For MTP paths we derive the label from the
 * inner (within-storage) path instead: "/" at the storage root, the inner
 * folder basename below it — matching what the breadcrumb already shows.
 *
 * An ADB path (`adb://{serial}/inner/path`) gets the same treatment: "/" at the
 * device root, the inner folder basename below it.
 *
 * We special-case ONLY the two device schemes. Every other path (including mounted
 * volume roots like `/Volumes/USB`, which keep their basename "USB") flows
 * through `getFolderName` unchanged.
 *
 * The one exception is a volume's root whose `rootLabel` names it (an SMB
 * share, minted in Rust): a share mounted at a disambiguated path
 * (`/Volumes/public-1`) is still called `public`, the name the header shows it by.
 */
export function deriveTabLabel(path: string, volume?: { path: string; rootLabel?: string | null }): string {
  // The Servers view has no folder: its path is the `smb://` sentinel, whose
  // "basename" would read "/". It's called what the switcher calls it.
  if (path === NETWORK_VOLUME_PATH) return tString('fileExplorer.navigation.networkVolume')
  if (volume?.rootLabel && path === volume.path) return volume.rootLabel
  if (isDeviceScheme(path)) {
    // `getDeviceDisplayPath` returns "/" at the storage or device root and
    // `/DCIM/Camera` for a subfolder; its basename is the tab label.
    return shownFolderName(getDeviceDisplayPath(path))
  }
  return shownFolderName(path)
}

/**
 * A TAB's label: {@link deriveTabLabel}, except on a server's share list, which is
 * called what the server is (`shareListServerLabel`), ❌ never its path's host key, which
 * is identity only. The kind comes from the pane routing, so it needs the volume id too.
 *
 * A search results tab is called what its search asked for, like the pane's header, ❌ never
 * its path's snapshot id. The tick keeps the title in step with a walk still filling the pane.
 */
export function tabLabelFor(tab: Location, volume?: { path: string; rootLabel?: string | null }): string {
  if (capabilitiesForPane(tab.volumeId, tab.path).kind === 'share-list') {
    return shareListServerLabel(tab.path) ?? tab.path
  }
  const snapshotId = snapshotIdFromPanePath(tab.path)
  if (snapshotId !== null) {
    void getMutationTick()
    return getSnapshot(snapshotId)?.label ?? tString('fileExplorer.navigation.searchResultsVolume')
  }
  return deriveTabLabel(tab.path, volume)
}
