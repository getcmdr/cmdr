/**
 * Keeps the Finder tags on stored search snapshots' rows what they are on disk.
 *
 * A folder's pane hears of a tag change through its listing. A results pane has no listing, so
 * the backend names every row whose tags may read differently (`tags-may-have-changed`: a write
 * from the menu, the keyboard, or an agent, landed or refused partway; an undo; a tag rename;
 * another client of a share), and this reads the ones a snapshot holds and patches those rows.
 * ❌ Never run the search again for it: that moves rows, and drops one the search found by its tag.
 *
 * **It reads the disk, ❌ never trusts what a write meant to do**, so a refused write shows the
 * tags the file really has. A read that failed or timed out leaves the row as it was.
 *
 * **One read at a time**, and a row named again while it's being read is read once more after:
 * two quick toggles can't land their answers in the wrong order.
 *
 * One subscription per window, like `snapshot-purge.ts`. `DETAILS.md` § "Tags on a snapshot's rows".
 */

import { onTagsMayHaveChanged, readTags } from '#lib/tauri-commands/index.js'
import { heldPathsByVolume, patchTagsInAllSnapshots } from './snapshot-store.svelte'
import { getAppLogger } from '#lib/logging/logger.js'
import type { UnlistenFn } from '@tauri-apps/api/event'

const log = getAppLogger('search')

/** The most rows one read asks for, the listing sweep's own chunk, so a slow share answers inside its deadline. */
const READ_CHUNK = 500

let unlisten: UnlistenFn | null = null
/** In flight, so a double init can't leak a second listener. */
let subscribing: Promise<void> | null = null
/** Rows named since the last read began. */
let named = new Set<string>()
let isReading = false

/** Subscribes this window's snapshot store to tag changes. Idempotent, and never throws. */
export async function initSnapshotTags(): Promise<void> {
  if (unlisten) return
  subscribing ??= onTagsMayHaveChanged((paths) => {
    for (const path of paths) named.add(path)
    void readNamedRows()
  })
    .then((fn) => {
      // A teardown that landed while we were subscribing wins.
      if (subscribing === null) {
        fn()
        return
      }
      unlisten = fn
    })
    .catch((err: unknown) => {
      log.warn("Couldn't subscribe the search snapshots to tag changes: {error}", { error: err })
    })
    .finally(() => {
      subscribing = null
    })
  return subscribing
}

/** Drops the listener. Safe without an init, safe twice, and safe while an init is still in flight. */
export function destroySnapshotTags(): void {
  unlisten?.()
  unlisten = null
  subscribing = null
  named = new Set()
}

async function readNamedRows(): Promise<void> {
  if (isReading) return
  isReading = true
  try {
    while (named.size > 0) {
      const held = heldPathsByVolume(named)
      named = new Set()
      for (const [volumeId, onVolume] of held) {
        const paths = [...onVolume]
        for (let start = 0; start < paths.length; start += READ_CHUNK) {
          await readRows(volumeId, paths.slice(start, start + READ_CHUNK))
        }
      }
    }
  } finally {
    isReading = false
  }
}

async function readRows(volumeId: string, paths: string[]): Promise<void> {
  try {
    const { data: rows, timedOut } = await readTags(volumeId, paths)
    if (timedOut) log.warn('Reading the tags of {count} search result rows timed out', { count: paths.length })
    patchTagsInAllSnapshots(volumeId, new Map(rows.map(({ path, tags }) => [path, tags])))
  } catch (error) {
    log.warn("Couldn't read the tags of {count} search result rows: {error}", { count: paths.length, error })
  }
}
