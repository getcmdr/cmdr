/**
 * The badge on a file icon that says "Cmdr opens this as a folder": which kind a row gets
 * (`openableBadgeKind`), and what its tooltip says (`openableBadgeTooltip`), naming the key that
 * really steps inside under the person's Enter setting for that kind.
 *
 * Kinds follow Settings > Opening files' rows: `archive` is the Archives row (the backend's
 * `isArchive`, plus an `.exe` the backend's probe confirmed as a self-extracting RAR this session),
 * `package` is "Documents and packages" (`.docx`, `.epub`, `.jar`, …). App bundles get none: they're
 * folders, so Finder-style browsing is no surprise there. ❌ No listing-time probing: an `.exe` gets
 * its badge only from `confirmed-sfx-archives` (filled by Enter's probe), never from a read here.
 *
 * Cheap per row (an extension check, one set lookup for `.exe` names); the tooltip reads settings
 * and shortcuts only when it shows.
 */

import type { FileEntry } from '../../types'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { getSetting } from '#lib/settings/index.js'
import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
import { isDiskImageName, isInstallerPackageName, mayHoldSfxArchive } from '../volume/archive-paths'
import { isConfirmedSfxArchive } from '../volume/confirmed-sfx-archives.svelte'
import {
  enterBehaviorFromSettings,
  enterFormatOf,
  isEnterAction,
  type ArchiveEnterSettingId,
} from './archive-enter-policy'
import { resolveActivation } from './entry-activation'

/** Which badge a row's icon wears: an archive, or a document or app package. */
export type OpenableBadgeKind = 'archive' | 'package'

/** What the views hand `FileIcon`: the kind, and its tooltip, built only when it shows. */
export interface OpenableBadge {
  kind: OpenableBadgeKind
  tooltip: () => string
}

/** The live inputs the tooltip reads, swappable in tests. */
export interface OpenableBadgeReads {
  readEnterSetting: (id: ArchiveEnterSettingId) => unknown
  shortcut: (commandId: 'nav.open' | 'nav.browseInside') => string | undefined
}

const LIVE_READS: OpenableBadgeReads = {
  readEnterSetting: (id) => getSetting(id),
  shortcut: (commandId) => shortcutAsText(commandId, 'tooltip'),
}

const DISK_IMAGE_KEYS: { withKey: MessageKey; noKey: MessageKey } = {
  withKey: 'fileExplorer.fileIcon.diskImageBadge',
  noKey: 'fileExplorer.fileIcon.diskImageBadgeNoKey',
}

const INSTALLER_KEYS: { withKey: MessageKey; noKey: MessageKey } = {
  withKey: 'fileExplorer.fileIcon.installerBadge',
  noKey: 'fileExplorer.fileIcon.installerBadgeNoKey',
}

const TOOLTIP_KEYS: Record<OpenableBadgeKind, { withKey: MessageKey; noKey: MessageKey }> = {
  archive: {
    withKey: 'fileExplorer.fileIcon.archiveBadge',
    noKey: 'fileExplorer.fileIcon.archiveBadgeNoKey',
  },
  package: {
    withKey: 'fileExplorer.fileIcon.packageBadge',
    noKey: 'fileExplorer.fileIcon.packageBadgeNoKey',
  },
}

function isConfirmedSfx(entry: Pick<FileEntry, 'name' | 'path' | 'isArchive'>): boolean {
  return entry.isArchive !== true && mayHoldSfxArchive(entry.name) && isConfirmedSfxArchive(entry.path)
}

/** The badge a row's icon wears, or `null` for a row Cmdr doesn't open as a folder (or a real folder). */
export function openableBadgeKind(
  entry: Pick<FileEntry, 'name' | 'path' | 'isDirectory' | 'isArchive'>,
): OpenableBadgeKind | null {
  if (entry.isDirectory) return null
  const format = enterFormatOf(entry)
  if (format === 'ooxml') return 'package'
  if (format === 'zip') return 'archive'
  return isConfirmedSfx(entry) ? 'archive' : null
}

/** The badge for a row in a pane at `panePath`, or `null` when it wears none. */
export function openableBadgeFor(entry: FileEntry, panePath: string): OpenableBadge | null {
  const kind = openableBadgeKind(entry)
  if (!kind) return null
  return { kind, tooltip: () => openableBadgeTooltip(entry, panePath) }
}

function tooltipKeys(name: string, kind: OpenableBadgeKind): { withKey: MessageKey; noKey: MessageKey } {
  if (isDiskImageName(name)) return DISK_IMAGE_KEYS
  if (isInstallerPackageName(name)) return INSTALLER_KEYS
  return TOOLTIP_KEYS[kind]
}

/**
 * The badge's tooltip: what the file is, and the key that opens it as a folder. Enter when Enter
 * browses it (its row set to Browse, a pane already inside an archive, a confirmed `.exe`), else
 * Browse inside's key (⌘↓), which always does; whichever has a key, else Browse inside by name.
 */
export function openableBadgeTooltip(
  entry: FileEntry,
  panePath: string,
  reads: OpenableBadgeReads = LIVE_READS,
): string {
  const kind = openableBadgeKind(entry)
  if (!kind) return ''
  const behavior = enterBehaviorFromSettings((id) => {
    const value = reads.readEnterSetting(id)
    return isEnterAction(value) ? value : 'ask'
  })
  // A badged row's answer doesn't take the volume: that only decides what Enter does with a plain file in a zip.
  const context = { panePath, volumeId: '', isSearchResultsView: false, behavior }
  const enterBrowses = isConfirmedSfx(entry) || resolveActivation(entry, context) === 'browse'
  const shortcut = (enterBrowses ? reads.shortcut('nav.open') : undefined) ?? reads.shortcut('nav.browseInside')
  const keys = tooltipKeys(entry.name, kind)
  return shortcut === undefined
    ? tString(keys.noKey, { command: tString('commands.navBrowseInside.label') })
    : tString(keys.withKey, { shortcut })
}
