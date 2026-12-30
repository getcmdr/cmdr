/** The completion toast's word about metadata that didn't come along. */

import type { TransferOperationType } from '#lib/file-explorer/types.js'
import type { MessageKey } from '#lib/intl/keys.gen.js'
import { formatConjunctionList } from '#lib/intl/list-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import type { LostMetadataClass, MetadataLeftBehind } from '#lib/ipc/bindings.js'

/** The catalog name of each metadata class, as it reads inside the note's list. Another program's data
 *  streams have a sentence of their own: that note says the destination can't store the rest, and many
 *  servers could store these. */
const METADATA_CLASS_KEYS: Record<Exclude<LostMetadataClass, 'alternateStreams'>, MessageKey> = {
  creationDates: 'transfer.metadataClass.creationDates',
  permissions: 'transfer.metadataClass.permissions',
  lockedAndHidden: 'transfer.metadataClass.lockedAndHidden',
  extendedAttributes: 'transfer.metadataClass.extendedAttributes',
  folderDates: 'transfer.metadataClass.folderDates',
}

/**
 * The notes about what a source item had and its copy lacks
 * (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata"): the
 * classes the destination couldn't store, in the backend's order, then another program's data, which
 * Cmdr didn't send. ❌ Never the counts: the log carries those.
 *
 * ❗ A move has sentences of its own: its originals are gone, so "stayed behind" would send the
 * person looking for their tags in the old place.
 */
export function metadataLeftBehindSentences({
  operationType,
  metadataLeftBehind: left,
}: {
  operationType: TransferOperationType
  metadataLeftBehind?: MetadataLeftBehind | null
}): string[] {
  const lost = (left?.classes ?? []).map((lost) => lost.class)
  const notStored = lost.filter((lostClass) => lostClass !== 'alternateStreams')
  const isMove = operationType === 'move'
  const sentences: string[] = []
  if (notStored.length > 0) {
    const classes = formatConjunctionList(notStored.map((lostClass) => tString(METADATA_CLASS_KEYS[lostClass])))
    sentences.push(
      tString(isMove ? 'transfer.metadataLeftBehindAfterMove' : 'transfer.metadataLeftBehind', { classes }),
    )
  }
  if (notStored.length < lost.length) {
    sentences.push(tString(isMove ? 'transfer.streamsNotMoved' : 'transfer.streamsNotCopied'))
  }
  return sentences
}
