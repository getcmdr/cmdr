import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'

/** The line above the list inside an archive that holds files no pane can show (`unlistedCount`). */
export function unlistedFilesText(count: number): string {
  return tString('fileExplorer.pane.unlistedInArchive', { count, countText: formatInteger(count) })
}
