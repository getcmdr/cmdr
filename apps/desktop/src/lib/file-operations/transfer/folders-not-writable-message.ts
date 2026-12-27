/**
 * What a permanent delete that can't remove everything says: the delete dialog up front, and the error
 * dialog for a start that skipped it. Backend: `crates/cmdr-operations/src/delete/unwritable_folders.rs`.
 */
import type { BlockedDeleteSource, FolderWriteBlock } from '#lib/ipc/bindings.js'
import { formatConjunctionList } from '#lib/intl/list-format.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { formatInteger } from '#lib/intl/number-format.js'
import { joinSentences } from '#lib/intl/sentence-join.js'
import { escapeHtml } from '#lib/tooltip/tooltip.js'
import { withoutEscapes } from '#lib/path/escape.js'
import { pathHtml } from './path-html.js'
import { shortItemName } from './short-item-name'
import { w, type FriendlyErrorMessage } from './transfer-error-catalog'

/** Selected items a permanent delete can't remove whole, by why. */
export interface UnwritableSelection {
  /** One of them, whose name the message uses when it's the only item selected. */
  path: string
  /** How many items are selected. */
  itemCount: number
  ownedByAnotherUser: number
  readOnly: number
  /** Locked, or holding something that is. */
  locked: number
  /** At least the first three of each kind, in the order picked. */
  named: readonly BlockedDeleteSource[]
}

const NAMED_PER_KIND = 3

/** Why a permanent delete doesn't start: folders in the selection take no changes from us, or items are locked. `stopped`: one
 *  that did start was refused, so it also says nothing went. */
export function foldersNotWritableMessage(
  selection: UnwritableSelection,
  { stopped = false }: { stopped?: boolean } = {},
): FriendlyErrorMessage {
  const { title, message, suggestion } = reasonFor(selection)
  if (!stopped) return { title, message, suggestion }
  return { title, message: joinSentences([message, w('foldersNotWritable.message.nothingDeleted')]), suggestion }
}

/** "Can’t delete “name”", for whatever keeps one item from going. Plain text, like every title. */
export function cantDeleteTitle(path: string): string {
  return w('foldersNotWritable.title.one', { name: shortItemName(path) })
}

/** A lock in the one item selected: what to unlock, and where it is, since it can sit deep inside. */
export function lockedItemMessage(path: string): FriendlyErrorMessage {
  return {
    title: cantDeleteTitle(path),
    message: w('fileLocked.itemLocked', { path: withoutEscapes(pathHtml(path)) }),
    suggestion: w('fileLocked.suggestion'),
  }
}

/** How many of the selected items can't go. */
export function blockedCount(
  selection: Pick<UnwritableSelection, 'ownedByAnotherUser' | 'readOnly' | 'locked'>,
): number {
  return selection.ownedByAnotherUser + selection.readOnly + selection.locked
}

function reasonFor(selection: UnwritableSelection): FriendlyErrorMessage {
  const { path, itemCount, ownedByAnotherUser, readOnly, locked, named } = selection
  // Turning on write access alone wouldn't get past another user's folder, so that one leads.
  const reason = ownedByAnotherUser > 0 ? 'ownedByAnotherUser' : readOnly > 0 ? 'readOnly' : 'locked'
  if (itemCount === 1 && reason === 'locked') return lockedItemMessage(named[0]?.lock ?? path)
  const suggestion = w(`foldersNotWritable.suggestion.${reason}`)
  if (itemCount === 1 && reason !== 'locked') {
    return {
      title: cantDeleteTitle(path),
      message: w(`foldersNotWritable.message.${reason}One`, { name: escapeHtml(shortItemName(path)) }),
      suggestion,
    }
  }
  const blockedText = formatInteger(blockedCount(selection))
  const sentences = [
    ownedByAnotherUser > 0
      ? w('foldersNotWritable.message.ownedByAnotherUserSome', {
          count: ownedByAnotherUser,
          names: namesOf(named, 'ownedByAnotherUser', ownedByAnotherUser),
        })
      : null,
    readOnly > 0
      ? w('foldersNotWritable.message.readOnlySome', { count: readOnly, names: namesOf(named, 'readOnly', readOnly) })
      : null,
    locked > 0
      ? w('foldersNotWritable.message.lockedSome', { count: locked, names: namesOf(named, 'locked', locked) })
      : null,
  ]
  return {
    title: w('foldersNotWritable.title.some', { blockedText, totalText: formatInteger(itemCount) }),
    message: joinSentences(sentences.filter((sentence) => sentence !== null)),
    suggestion,
  }
}

/** "app, lib, photos, and 2 more", escaped: the items of one kind, out of `count`. */
function namesOf(named: readonly BlockedDeleteSource[], block: FolderWriteBlock, count: number): string {
  const names = named
    .filter((one) => one.block === block)
    .slice(0, NAMED_PER_KIND)
    .map((one) => escapeHtml(shortItemName(one.path)))
  const more = count - names.length
  if (more > 0) names.push(tString('transfer.compress.leftOutMore', { countText: formatInteger(more), count: more }))
  return formatConjunctionList(names)
}
