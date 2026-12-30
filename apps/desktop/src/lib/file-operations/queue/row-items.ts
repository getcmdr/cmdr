/**
 * What a queue row says it does and acts on: "Copying", "2 folders and 1 file" or
 * a lone item's name, the names behind that on hover, and the short name of the folder they come from. The backend
 * spells out `OperationItems` once, at registration; this only words it.
 * DETAILS § "Row layout".
 */

import type { OperationItems, OperationSnapshot } from '#lib/ipc/bindings.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { withoutEscapes } from '#lib/path/escape.js'
import { shownPath } from '#lib/path/grammar.js'
import { shortName } from '../transfer/short-item-name'

/**
 * The action word ("Copying"). An edit of a zip says what it does to its entries: its operation
 * type knows only that a zip changes. An extract is a copy by its type. ❗ Not for a reversal, which `reversal-wording.ts` names.
 */
export function operationVerb(operation: Pick<OperationSnapshot, 'operationType' | 'items'>): string {
  if (operation.items?.extracts) return tString('operationLog.interrupted.extracting')
  return tString('queue.row.label', { type: operation.items?.zipEdit ?? operation.operationType })
}

/**
 * A lone item by its name, else "2 folders and 1 file" where the starter said which is which, else
 * "3 items". ❗ Holds a person's file name: for the screen, ❌ never a log line or a report.
 */
export function itemsPhrase(items: OperationItems): string {
  if (items.count === 1 && items.names.length === 1) return shortName(items.names[0])
  const { kinds } = items
  if (kinds === null) {
    return tString('queue.row.itemCount', { countText: formatInteger(items.count), count: items.count })
  }
  const folders = tString('queue.row.folderCount', { countText: formatInteger(kinds.folders), count: kinds.folders })
  const files = tString('queue.row.fileCount', { countText: formatInteger(kinds.files), count: kinds.files })
  if (kinds.files === 0) return folders
  if (kinds.folders === 0) return files
  return tString('queue.row.foldersAndFiles', { folders, files })
}

/** The first names, one per line, then how many more there are. */
export function itemsTooltip(items: OperationItems): string {
  const more = items.count - items.names.length
  if (more <= 0) return items.names.join('\n')
  return [...items.names, tString('queue.row.itemsMore', { countText: formatInteger(more), count: more })].join('\n')
}

/**
 * A location as a person reads it: this OS's separators (`shownPath`: `C:\x` on Windows) and
 * every escape as U+FFFD. The backend sends each location in the app's wire spelling (`C:/x`).
 */
export function shownLocation(location: string): string {
  return withoutEscapes(shownPath(location))
}

/**
 * A side of an operation whose starter named no items: its last name, but the whole folder for a synchronize
 * run, whose two folders often share their last name ("~/Photos → Backup/Photos").
 */
export function sideName(operationType: OperationSnapshot['operationType'], side: string | null): string {
  if (!side) return ''
  return operationType === 'sync' ? shownLocation(side) : locationName(side)
}

/** What the two folders of a copy or move are called, where its row says. */
export interface FolderNames {
  source?: string
  destination?: string
}

/**
 * The two folders of a copy or move as a sentence names them ("now in “backup”"). A drive's, server's, or
 * phone's top folder goes by its name, ❌ never "/".
 */
export function folderNames({ operationType, items }: OperationSnapshot): FolderNames | undefined {
  if (items === null || (operationType !== 'copy' && operationType !== 'move')) return undefined
  const name = (location: string | null) => (location === null ? undefined : shownLocation(locationName(location)))
  return { source: name(items.from), destination: name(items.to) }
}

/** The last folder of a display path (`~/Dropbox` → `Dropbox`), or the whole of
 *  one with nothing past its root (`~`, `/`, a volume's own name). */
export function locationName(location: string): string {
  const trimmed = location.replace(/\/+$/, '')
  const slash = trimmed.lastIndexOf('/')
  return slash >= 0 ? trimmed.slice(slash + 1) : location
}
