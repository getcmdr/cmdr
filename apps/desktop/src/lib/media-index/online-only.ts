/**
 * The words for photos image indexing leaves out because their bytes are only in the cloud. Cmdr
 * never downloads a photo to index it, so nobody may read "all indexed", or a queue that never moves,
 * while some were left out. Every place that shows a drive's or a folder's indexing state takes its
 * line from here.
 */

import { formatInteger } from '#lib/intl/number-format.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import type { TranslationParams } from '#lib/intl/messages.svelte.js'

type Translate = (key: MessageKey, params?: TranslationParams) => string

/** "1,204 photos are only in the cloud, …", or `null` with none, or while the backend doesn't know yet. */
export function onlineOnlyLine(count: number | null | undefined, t: Translate): string | null {
  if (!count) return null
  return t('fileExplorer.imageIndex.onlineOnly', { count, countText: formatInteger(count) })
}

/** How far indexing got where photos were left out: "12 of 50 images indexed. 38 photos are only in …". */
export function someIndexedLine(done: number, total: number, onlineOnly: string, t: Translate): string {
  const first = t('fileExplorer.imageIndex.someIndexed', {
    done,
    doneText: formatInteger(done),
    total,
    totalText: formatInteger(total),
  })
  return t('common.sentenceJoin', { first, second: onlineOnly })
}
