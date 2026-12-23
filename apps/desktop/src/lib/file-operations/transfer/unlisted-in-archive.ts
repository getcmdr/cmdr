/**
 * What taking items out of an archive says about the files it still holds that no pane shows:
 * how many, and to keep the archive. The pane's own line says it while browsing
 * (`#lib/file-explorer/pane/listing/unlisted-files-text.ts`).
 */

import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
import { tString } from '#lib/intl/messages.svelte.js'

/** The one sentence, or nothing when the archive showed everything it holds. */
export function unlistedInArchiveSentences(count: number | undefined): string[] {
  if (count === undefined || count <= 0) return []
  return [tString('transfer.unlistedInArchive', { count, countText: formatNumber(count) })]
}
