/**
 * What "Copy the rest" and "Move the rest" say about the files the stopped job had brought already. The
 * engine counts them as skipped, but nobody chose that, so they read as "already there". For a move they are
 * in both places: the stopped job hadn't removed their originals, and "the rest" leaves both alone.
 */

import { formatInteger } from '#lib/intl/number-format.js'
import { tString } from '#lib/intl/messages.svelte.js'

/** The line of the done state, or none without any. */
export function broughtBeforeLines(files: number | undefined, isMove: boolean): string[] {
  const key = 'fileOperations.transferProgress.doneBroughtBefore'
  return worded(isMove ? `${key}Move` : key, files)
}

/** The sentence of the toast, or none without any. */
export function broughtBeforeSentences(files: number | undefined, isMove: boolean): string[] {
  return worded(isMove ? 'transfer.broughtBeforeMove' : 'transfer.broughtBefore', files)
}

function worded(
  key:
    | 'fileOperations.transferProgress.doneBroughtBefore'
    | 'fileOperations.transferProgress.doneBroughtBeforeMove'
    | 'transfer.broughtBefore'
    | 'transfer.broughtBeforeMove',
  files: number | undefined,
): string[] {
  if (files === undefined || files <= 0) return []
  return [tString(key, { count: files, countText: formatInteger(files) })]
}
