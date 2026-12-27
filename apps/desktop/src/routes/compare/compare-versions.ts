/**
 * Whose version each side is, for two versions of one file (`CompareWindowInput.version`): two sides called
 * “site.conf” would leave the person guessing which one is theirs.
 */

import type { MessageKey } from '#lib/intl/keys.gen.js'
import { tString } from '#lib/intl/messages.svelte.js'
import { shownName } from '#lib/path/escape.js'
import type { CompareOpenResult } from '#lib/tauri-commands/index.js'
import { COMPARE_VERSIONS, type CompareVersion } from '#lib/file-compare/compare-inputs.js'

export interface SideVersions {
  left: CompareVersion | null
  right: CompareVersion | null
}

const VERSION_KEYS: Record<CompareVersion, MessageKey> = {
  mine: 'compare.version.mine',
  server: 'compare.version.server',
  device: 'compare.version.device',
  zip: 'compare.version.zip',
}

/** Reads the window's own URL. Anything it doesn't know is a file like any other. */
export function versionsIn(params: URLSearchParams): SideVersions {
  const read = (name: string): CompareVersion | null =>
    COMPARE_VERSIONS.find((version) => version === params.get(name)) ?? null
  return { left: read('leftVersion'), right: read('rightVersion') }
}

/** A side's name as a person reads it. ❌ Not an address: `shownName` drops bytes that aren't text. */
export function sideName(fileName: string, version: CompareVersion | null): string {
  const shown = shownName(fileName)
  return version === null ? shown : tString(VERSION_KEYS[version], { fileName: shown })
}

/** `result` as the window shows it: every name in it says whose version it is. */
export function withVersions(result: CompareOpenResult, { left, right }: SideVersions): CompareOpenResult {
  return {
    ...result,
    left: { ...result.left, fileName: sideName(result.left.fileName, left) },
    right: { ...result.right, fileName: sideName(result.right.fileName, right) },
  }
}
