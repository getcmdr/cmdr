/**
 * Per-ROW capability gates: what one entry in a pane can do, where the pane-level
 * answer (`capabilitiesForPane` in `volume-capabilities.ts`) isn't enough. Each
 * gate takes the row's own path, because a routed pane (an archive, the `.git`
 * portal, a restic snapshot) keeps its parent drive's `volumeId`, so only the path
 * knows whether a real file sits behind the row.
 */

import { capabilitiesFor, paneRowsAreOsVisible } from './volume-capabilities'
import { pathInsideArchive } from './archive-paths'
import { isVirtualGitPath } from '../../git/path-detection'
import { isVirtualResticPath } from '../../restic/path-detection'
import { getShowVirtualGitPortal } from '#lib/settings/reactive-settings.svelte.js'
import { isPlainFilesystemPath } from '#lib/path/canonical.js'

/**
 * Whether ONE row hands out a path the OS filesystem knows: the gate behind
 * "Share…", which needs a file URL a share service can actually read.
 *
 * Three questions, and each one needs a different input, which is why this can't
 * collapse into a single kind lookup:
 *
 * 1. The VOLUME (`paneRowsAreOsVisible`) rules out phones and the host list.
 * 2. The ROW's path rules out an archive's insides. `capabilitiesForPane` is the
 *    wrong tool here: it uses the WIDE archive check, which would call the `.zip`
 *    file itself unshareable, and sharing a freshly-made archive is the point.
 * 3. The row's path again, for the virtual `.git` portal, and only while the
 *    portal is switched ON (with it off the same path is whatever is on disk),
 *    and for a restic repo's snapshot view (the `Browse snapshots` row itself
 *    included: it has no inode).
 */
export function rowIsOsVisible(volumeId: string, rowPath: string): boolean {
  if (!paneRowsAreOsVisible(capabilitiesFor(volumeId).kind)) return false
  if (pathInsideArchive(rowPath)) return false
  if (isVirtualResticPath(rowPath)) return false
  return !rowIsServedByGitPortal(rowPath)
}

/**
 * Whether ONE row is a file another app on this Mac can open by its path: the gate
 * in front of every hand-off to an outside app (F4's editor, Enter's default app).
 *
 * `rowIsOsVisible` plus the PATH scheme (`isPlainFilesystemPath`), which holds with
 * no volume to ask: a search-results pane's own volume is virtual, and an unplugged
 * phone has left the volume list while its rows still read `adb://…`.
 *
 * ❗ The instant half only. A direct SMB share whose macOS mount went away keeps
 * `/Volumes/…` rows and has no switcher row to classify, so it passes here; the
 * backend's `open_path` asks the volume itself (`crates/cmdr-file-tools/src/default_app.rs`).
 */
export function rowHasFileOnThisMac(volumeId: string, rowPath: string): boolean {
  return isPlainFilesystemPath(rowPath) && rowIsOsVisible(volumeId, rowPath)
}

/**
 * Whether ONE row lives on a phone or a server that macOS doesn't mount (MTP, ADB,
 * SFTP, S3, WebDAV, NFS where not OS-mounted): the VOLUME half of `rowIsOsVisible`
 * alone, plus the path scheme, so a search-results row reading `adb://…` counts too.
 * An archive entry, a `.git`-portal row, or a restic snapshot row on a local disk or
 * a mounted share answers false: its container is a file on this Mac.
 *
 * Quick Look's cursor-follow paces on it: a pull from such a volume stops only between
 * transfer windows (up to 8 MiB over MTP), so it waits longer before asking.
 */
export function rowIsOnPhoneOrServer(volumeId: string, rowPath: string): boolean {
  return !isPlainFilesystemPath(rowPath) || !paneRowsAreOsVisible(capabilitiesFor(volumeId).kind)
}

/**
 * Whether a tag can be stored on one row, the gate on the context menu's tag colors: the
 * volume has to store xattrs, and the row has to be a real entry on it. Not
 * `rowIsOsVisible`: a tag goes through the volume, so a share whose macOS mount is gone
 * still takes one, and a share reached only through a phone's or server's protocol doesn't.
 */
export function rowCanHoldTags(volumeId: string, rowPath: string): boolean {
  if (!capabilitiesFor(volumeId).canStoreXattrs) return false
  if (pathInsideArchive(rowPath)) return false
  if (isVirtualResticPath(rowPath)) return false
  return !rowIsServedByGitPortal(rowPath)
}

/**
 * Whether "Change attributes" can act on one row, the gate on its context menu row: the volume
 * changes attributes (`canChangeAttributes`), and the row is a real entry on it, never one a route
 * serves (an archive's insides, a `.git` snapshot, a backup), which the start refuses. A `.zip`
 * FILE is a real entry, so it stays offered.
 */
export function rowCanChangeAttributes(volumeId: string, rowPath: string): boolean {
  if (!capabilitiesFor(volumeId).canChangeAttributes) return false
  if (pathInsideArchive(rowPath)) return false
  if (isVirtualResticPath(rowPath)) return false
  return !rowIsServedByGitPortal(rowPath)
}

/**
 * Whether the virtual `.git` portal serves ONE row, so it's read-only whatever
 * the pane says. A repo's `.git/` pane is writable, yet its `worktrees` and
 * `branches` rows stand in for git's real folders at the same path: renaming
 * one would rename git's own folder and break every linked worktree. Only while
 * the portal is ON, since with it off the same path is whatever is on disk.
 */
export function rowIsServedByGitPortal(rowPath: string): boolean {
  return getShowVirtualGitPortal() && isVirtualGitPath(rowPath)
}

/**
 * Whether "Copy share link" applies to a row: a FILE (a link names one object),
 * on a volume that mints links, and not inside an archive (an entry in a zip on a
 * bucket isn't an object of its own). The narrow archive check, for the reason
 * `rowIsOsVisible` gives: the `.zip` file itself is an object and shares fine.
 */
export function rowCanShareLink(volumeId: string, row: { path: string; isDirectory: boolean }): boolean {
  if (row.isDirectory) return false
  if (!capabilitiesFor(volumeId).canShareLinks) return false
  return !pathInsideArchive(row.path)
}
