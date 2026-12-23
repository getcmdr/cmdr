/**
 * What the message about files that stayed closed says: one line per reason, with the first few
 * names under it. Pure; `SelectionProblemsToastContent.svelte` draws it.
 */

import type { ClosedFile, StayedClosed } from '#lib/tauri-commands/index.js'
import { basenameOf, type CanonicalPath } from '#lib/path/canonical.js'
import { tString } from '#lib/intl/messages.svelte.js'

/** Names shown per reason. A toast is no list: the rest is a count. */
export const NAMES_PER_REASON = 3

export interface ClosedGroup {
  reason: string
  names: string[]
  /** How many more files have this reason. */
  more: number
}

/** The files by reason, in the order each reason first comes up. */
export function groupClosedFiles(closed: readonly ClosedFile[]): ClosedGroup[] {
  const groups = new Map<string, ClosedGroup>()
  for (const file of closed) {
    const reason = reasonText(file.reason)
    let group = groups.get(reason)
    if (group === undefined) {
      group = { reason, names: [], more: 0 }
      groups.set(reason, group)
    }
    // An app path: `/`-separated, whatever the OS (`basenameOf`).
    if (group.names.length < NAMES_PER_REASON) group.names.push(basenameOf(file.path as CanonicalPath))
    else group.more += 1
  }
  return [...groups.values()]
}

function reasonText(reason: StayedClosed): string {
  switch (reason.type) {
    case 'gone':
      return tString('fileExplorer.openSelection.reason.gone')
    case 'noApp':
      return tString('fileExplorer.openSelection.reason.noApp')
    case 'runsWhenOpened':
      return tString('fileExplorer.openSelection.reason.runsWhenOpened')
    case 'ruleAppMissing':
      return tString('fileExplorer.openSelection.reason.ruleAppMissing', {
        extension: reason.extension,
        appName: reason.appName,
      })
    case 'notOnThisMac':
      return tString('fileExplorer.openSelection.reason.notOnThisMac')
    case 'noPlainPath':
      return tString('fileExplorer.openSelection.reason.noPlainPath')
    case 'notOpened':
      return tString('fileExplorer.openSelection.reason.notOpened')
    case 'timedOut':
      return tString('fileExplorer.openSelection.reason.timedOut')
  }
}
